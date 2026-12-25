use std::sync::Arc;
use std::time::{Duration, Instant};

use iris_gpu_api::SharedTextureImporter;
use iris_render_api::{OverlayRenderer, RendererHost, RendererInit};

use crate::gpu::GpuContext;
use crate::renderer::WgpuRenderer;

/// Retained device/queue + adapter TTL when `wgpu_keep_gpu` is on.
const GPU_CACHE_TTL: Duration = Duration::from_secs(300);
/// Adapter-only TTL: skips the ~50 ms adapter enumeration.
const ADAPTER_CACHE_TTL: Duration = Duration::from_secs(60);

struct Cached {
    monitor: isize,
    adapter: wgpu::Adapter,
    gpu: Option<GpuContext>,
}

pub struct WgpuHost {
    cache_enabled: bool,
    keep_gpu: bool,
    importer: Arc<dyn SharedTextureImporter>,
    cached: Option<Cached>,
    deadline: Option<Instant>,
}

impl WgpuHost {
    /// `cache_enabled` is false when the user opted out of the warm path
    /// (`park_secs = 0` and no retained device).
    pub fn new(
        cache_enabled: bool,
        keep_gpu: bool,
        importer: Arc<dyn SharedTextureImporter>,
    ) -> Self {
        Self {
            cache_enabled,
            keep_gpu,
            importer,
            cached: None,
            deadline: None,
        }
    }
}

impl RendererHost for WgpuHost {
    fn create(&mut self, init: RendererInit) -> Result<Box<dyn OverlayRenderer>, String> {
        let monitor = init.monitor_handle;
        let cached = if self.cache_enabled {
            self.cached.take()
        } else {
            None
        };
        self.deadline = None;
        let (gpu, adapter) = match cached {
            Some(cached) if cached.monitor == monitor => (cached.gpu, Some(cached.adapter)),
            Some(_) => (None, None),
            None => (None, None),
        };
        log::info!(
            "prepare: reused_gpu={} (monitor 0x{:x})",
            gpu.is_some(),
            monitor
        );
        let renderer = WgpuRenderer::new(init, gpu, adapter, self.importer.clone())?;
        if self.cache_enabled {
            self.cached = Some(Cached {
                monitor,
                adapter: renderer.adapter(),
                gpu: self.keep_gpu.then(|| renderer.gpu().clone()),
            });
        }
        Ok(Box::new(renderer))
    }

    fn adopt(&mut self, monitor_handle: isize) {
        if !self.cache_enabled {
            return;
        }
        if self
            .cached
            .as_ref()
            .is_some_and(|cached| cached.monitor == monitor_handle)
        {
            let ttl = if self.keep_gpu {
                GPU_CACHE_TTL
            } else {
                ADAPTER_CACHE_TTL
            };
            self.deadline = Some(Instant::now() + ttl);
        }
    }

    fn cache_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn retains_device(&self) -> bool {
        self.cache_enabled
            && self.keep_gpu
            && self
                .cached
                .as_ref()
                .is_some_and(|cached| cached.gpu.is_some())
    }

    fn expire(&mut self) {
        self.cached = None;
        self.deadline = None;
    }
}
