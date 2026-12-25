//! Platform-neutral async host for element detectors.
//!
//! Owns the request queue, coalescing, sequencing, timing and result channel.
//! A backend only supplies [`DetectorEngine`]: snapshot rebuild plus the three
//! point queries. This owns the queue/cache/scheduler half without any Windows
//! dependency.

use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use crate::ui_element::{
    DetectionPolicy, DetectorConfig, ElementDetection, ElementQuery, PointCache, UiElement,
    UiElementDetector, empty_element,
};

/// OS-specific half of an element detector.
pub trait DetectorEngine: 'static {
    /// Called once on the worker thread before any COM/AX calls.
    fn init_thread(&mut self) {}
    /// Called when the worker thread is about to exit.
    fn shutdown_thread(&mut self) {}
    /// Rebuild the session snapshot.
    fn rebuild(&mut self, config: &DetectorConfig, policy: &DetectionPolicy);
    /// Resolve one request against the current snapshot.
    fn detect(
        &mut self,
        query: ElementQuery,
        cache: &mut PointCache,
        config: &DetectorConfig,
        policy: &DetectionPolicy,
    ) -> Option<UiElement>;
    /// Drop backend-owned caches without rebuilding the snapshot.
    fn reset_cache(&mut self) {}
}

struct Pending {
    query: ElementQuery,
    sequence: u64,
    enqueued: Instant,
}

struct State {
    config: DetectorConfig,
    policy: DetectionPolicy,
    pending: HashMap<u8, Pending>,
    rebuild_gen: u64,
    done_gen: u64,
    clear_cache: bool,
    stop: bool,
}

struct Inner {
    state: Mutex<State>,
    wake: Condvar,
    results: Mutex<Vec<ElementDetection>>,
    next_sequence: AtomicU64,
}

/// Async scheduler shared by all backends.
pub struct DetectorHost<E: DetectorEngine> {
    inner: Arc<Inner>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    _engine: PhantomData<fn() -> E>,
}

impl<E: DetectorEngine> DetectorHost<E> {
    pub fn new(engine: E) -> Self
    where
        E: Send,
    {
        Self::with_factory(move || engine)
    }

    /// Create the engine inside the worker thread. Needed for COM/AX backends
    /// whose interfaces are thread-affine and therefore not `Send`.
    pub fn with_factory<F>(factory: F) -> Self
    where
        F: FnOnce() -> E + Send + 'static,
    {
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                config: DetectorConfig::default(),
                policy: DetectionPolicy::default(),
                pending: HashMap::new(),
                rebuild_gen: 0,
                done_gen: 0,
                clear_cache: false,
                stop: false,
            }),
            wake: Condvar::new(),
            results: Mutex::new(Vec::new()),
            next_sequence: AtomicU64::new(1),
        });
        let worker_inner = Arc::clone(&inner);
        let thread = std::thread::Builder::new()
            .name("iris-ui-detect".into())
            .spawn(move || worker(worker_inner, factory))
            .expect("spawn UI detector thread");
        Self {
            inner,
            thread: Mutex::new(Some(thread)),
            _engine: PhantomData,
        }
    }

    /// Override tuning values before the next snapshot rebuild.
    pub fn set_policy(&self, policy: DetectionPolicy) {
        self.inner.state.lock().unwrap().policy = policy;
    }
}

impl<E: DetectorEngine> UiElementDetector for DetectorHost<E> {
    fn configure(&self, config: DetectorConfig) {
        let mut state = self.inner.state.lock().unwrap();
        state.config = config;
        state.rebuild_gen += 1;
        drop(state);
        // The worker rebuilds before draining queued requests. Never block the
        // UI thread here: cross-process accessibility calls can be slow.
        self.inner.wake.notify_all();
    }

    fn request(&self, query: ElementQuery) {
        let sequence = self.inner.next_sequence.fetch_add(1, Ordering::Relaxed);
        let mut state = self.inner.state.lock().unwrap();
        // Same-type requests collapse: only the newest point matters.
        state.pending.insert(
            query.bucket(),
            Pending {
                query,
                sequence,
                enqueued: Instant::now(),
            },
        );
        self.inner.wake.notify_all();
    }

    fn take_results(&self) -> Vec<ElementDetection> {
        std::mem::take(&mut self.inner.results.lock().unwrap())
    }

    fn reset_cache(&self) {
        self.inner.state.lock().unwrap().clear_cache = true;
        self.inner.wake.notify_all();
    }
}

impl<E: DetectorEngine> Drop for DetectorHost<E> {
    fn drop(&mut self) {
        self.inner.state.lock().unwrap().stop = true;
        self.inner.wake.notify_all();
        if let Some(thread) = self.thread.lock().unwrap().take() {
            // A cross-process COM/AX call may be stuck. Wait briefly, then
            // detach instead of freezing the UI thread forever.
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
            while !thread.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

fn worker<E: DetectorEngine, F: FnOnce() -> E>(inner: Arc<Inner>, factory: F) {
    let mut engine = factory();
    engine.init_thread();
    let mut cache: PointCache = None;

    loop {
        let mut state = inner.state.lock().unwrap();
        let poll = state.policy.poll_interval;
        if state.stop {
            break;
        }
        if state.done_gen < state.rebuild_gen {
            let config = state.config.clone();
            let policy = state.policy.clone();
            let generation = state.rebuild_gen;
            drop(state);
            engine.rebuild(&config, &policy);
            cache = None;
            state = inner.state.lock().unwrap();
            state.done_gen = generation;
            continue;
        }
        if state.clear_cache {
            cache = None;
            engine.reset_cache();
            state.clear_cache = false;
        }
        if state.pending.is_empty() {
            let (next, _) = inner
                .wake
                .wait_timeout(state, poll)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
            continue;
        }
        let config = state.config.clone();
        let policy = state.policy.clone();
        let pending: Vec<Pending> = state.pending.drain().map(|(_, item)| item).collect();
        drop(state);

        for item in pending {
            let started = Instant::now();
            let queue_wait_ms = started.saturating_duration_since(item.enqueued).as_millis() as u64;
            let element = engine
                .detect(item.query, &mut cache, &config, &policy)
                .unwrap_or_else(empty_element);
            inner.results.lock().unwrap().push(ElementDetection {
                element,
                query: item.query,
                sequence: item.sequence,
                queue_wait_ms,
                detection_ms: started.elapsed().as_millis() as u64,
            });
        }
    }
    engine.shutdown_thread();
}
