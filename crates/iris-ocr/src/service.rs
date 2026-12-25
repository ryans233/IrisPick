//! A small lazy OCR worker.
//!
//! `OcrService` owns one background thread and at most one loaded engine. A new
//! request replaces any waiting request and marks the in-flight one stale;
//! long-running work checks that token at tile/line boundaries. After an idle
//! timeout the engine (and therefore the ONNX Runtime sessions) is dropped,
//! keeping the resident screenshot app's baseline memory low.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::assets::{MODEL_DIR_ENV, discover_model_dir};
use crate::engine::{OcrEngine, OcrEngineConfig, default_threads};
use crate::error::{OcrError, Result};
use crate::types::OcrDocument;

pub const THREADS_ENV: &str = "IRISPICK_OCR_THREADS";
pub const IDLE_SECS_ENV: &str = "IRISPICK_OCR_IDLE_SECS";
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub struct OcrServiceConfig {
    /// Explicit model directory. `None` means auto-discover with
    /// [`discover_model_dir`] when the worker first loads the engine.
    pub model_dir: Option<PathBuf>,
    pub threads: usize,
    pub idle_timeout: Duration,
}

impl Default for OcrServiceConfig {
    fn default() -> Self {
        Self {
            model_dir: None,
            threads: default_threads(),
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
        }
    }
}

impl OcrServiceConfig {
    pub fn new(model_dir: impl Into<PathBuf>) -> Self {
        Self {
            model_dir: Some(model_dir.into()),
            ..Self::default()
        }
    }

    /// Read `IRISPICK_OCR_MODEL_DIR`, `IRISPICK_OCR_THREADS` and
    /// `IRISPICK_OCR_IDLE_SECS`. Invalid values are ignored (with the default
    /// retained), matching the rest of `iris-config`'s env handling.
    pub fn from_env() -> Self {
        let mut config = Self::default();
        if let Some(value) = std::env::var_os(MODEL_DIR_ENV)
            && !value.is_empty()
        {
            config.model_dir = Some(PathBuf::from(value));
        }
        if let Ok(value) = std::env::var(THREADS_ENV)
            && let Ok(threads) = value.trim().parse::<usize>()
            && (1..=64).contains(&threads)
        {
            config.threads = threads;
        }
        if let Ok(value) = std::env::var(IDLE_SECS_ENV)
            && let Ok(secs) = value.trim().parse::<u64>()
        {
            config.idle_timeout = Duration::from_secs(secs.min(3600));
        }
        config
    }
}

pub struct OcrResultHandle {
    id: u64,
    rx: Receiver<Result<OcrDocument>>,
}

impl OcrResultHandle {
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Poll without blocking. `Some(Err(OcrError::Cancelled))` means the
    /// request was superseded (its reply sender was dropped) or the worker
    /// stopped before answering.
    pub fn try_take(&mut self) -> Option<Result<OcrDocument>> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(OcrError::Cancelled)),
        }
    }

    /// Blocking convenience for tests/probes. The UI must use `try_take`.
    pub fn wait(&self) -> Result<OcrDocument> {
        self.rx.recv().unwrap_or(Err(OcrError::Cancelled))
    }
}

struct Job {
    id: u64,
    rgba: Arc<[u8]>,
    width: u32,
    height: u32,
    reply: SyncSender<Result<OcrDocument>>,
}

struct State {
    pending: Option<Job>,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    ready: Condvar,
    latest: AtomicU64,
    engine_loaded: AtomicBool,
}

struct Inner {
    shared: Arc<Shared>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Mark any in-flight work stale, then wake the worker so it exits
        // after the current small cancellation check.
        self.shared.latest.fetch_add(1, Ordering::SeqCst);
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.shutdown = true;
        state.pending = None;
        drop(state);
        self.shared.ready.notify_all();
    }
}

pub struct OcrService {
    inner: Arc<Inner>,
}

impl Clone for OcrService {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl OcrService {
    pub fn new(config: OcrServiceConfig) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                pending: None,
                shutdown: false,
            }),
            ready: Condvar::new(),
            latest: AtomicU64::new(0),
            engine_loaded: AtomicBool::new(false),
        });
        let worker_shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("iris-ocr-worker".into())
            .spawn(move || worker_loop(worker_shared, config))
            .expect("spawn iris OCR worker thread");
        Self {
            inner: Arc::new(Inner { shared }),
        }
    }

    /// Submit an image. The previous pending request (if any) is discarded and
    /// the currently running one is cancelled at its next checkpoint.
    pub fn submit(&self, rgba: Arc<[u8]>, width: u32, height: u32) -> OcrResultHandle {
        let id = self.inner.shared.latest.fetch_add(1, Ordering::SeqCst) + 1;
        let (reply, rx) = mpsc::sync_channel(1);
        let job = Job {
            id,
            rgba,
            width,
            height,
            reply,
        };
        let mut state = self
            .inner
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.pending = Some(job);
        drop(state);
        self.inner.shared.ready.notify_one();
        OcrResultHandle { id, rx }
    }

    /// Discard any waiting request and mark the in-flight one stale. Used
    /// when the overlay closes or its selection is reset.
    pub fn cancel(&self) {
        self.inner.shared.latest.fetch_add(1, Ordering::SeqCst);
        let mut state = self
            .inner
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.pending = None;
        drop(state);
        self.inner.shared.ready.notify_all();
    }

    /// Whether the worker currently holds loaded model sessions. This is
    /// primarily useful for diagnostics and for verifying idle unload.
    pub fn is_engine_loaded(&self) -> bool {
        self.inner.shared.engine_loaded.load(Ordering::SeqCst)
    }
}

fn worker_loop(shared: Arc<Shared>, config: OcrServiceConfig) {
    let mut engine: Option<OcrEngine> = None;
    let mut idle_deadline: Option<Instant> = None;

    loop {
        let job = {
            let mut state = shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if let Some(job) = state.pending.take() {
                    break Some(job);
                }
                if state.shutdown {
                    break None;
                }
                if engine.is_some() {
                    let deadline = idle_deadline.unwrap_or_else(Instant::now);
                    let now = Instant::now();
                    if now >= deadline {
                        engine = None;
                        shared.engine_loaded.store(false, Ordering::SeqCst);
                        idle_deadline = None;
                        continue;
                    }
                    let (next, timeout) = shared
                        .ready
                        .wait_timeout(state, deadline.saturating_duration_since(now))
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state = next;
                    if timeout.timed_out() {
                        continue;
                    }
                } else {
                    state = shared
                        .ready
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            }
        };

        let Some(job) = job else {
            break;
        };
        if job.id != shared.latest.load(Ordering::SeqCst) {
            continue;
        }

        if engine.is_none() {
            let loaded = load_engine(&config);
            match loaded {
                Ok(next) => {
                    engine = Some(next);
                    shared.engine_loaded.store(true, Ordering::SeqCst);
                }
                Err(err) => {
                    let _ = job.reply.send(Err(err));
                    continue;
                }
            }
        }

        let Some(active) = engine.as_mut() else {
            continue;
        };
        let result = active.recognize_cancellable(&job.rgba, job.width, job.height, &|| {
            shared.latest.load(Ordering::SeqCst) != job.id
        });
        if job.id == shared.latest.load(Ordering::SeqCst) {
            let _ = job.reply.send(result);
        }
        idle_deadline = Some(Instant::now() + config.idle_timeout);
    }
    // `engine` drops here, releasing ONNX Runtime sessions.
    shared.engine_loaded.store(false, Ordering::SeqCst);
}

fn load_engine(config: &OcrServiceConfig) -> Result<OcrEngine> {
    let dir = match &config.model_dir {
        Some(dir) => dir.clone(),
        None => discover_model_dir(None)?,
    };
    OcrEngine::load(
        &dir,
        &OcrEngineConfig {
            threads: config.threads.max(1),
        },
    )
}
