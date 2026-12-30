//! Shared wgpu device/queue and surface negotiation.

#[derive(Clone)]
pub struct GpuContext {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// Native backend: DX12 is required for the Windows shared-texture import,
/// Metal for the macOS port. Other hosts use wgpu's primary set.
#[cfg(windows)]
pub const NATIVE_BACKENDS: wgpu::Backends = wgpu::Backends::DX12;
#[cfg(target_os = "macos")]
pub const NATIVE_BACKENDS: wgpu::Backends = wgpu::Backends::METAL;
#[cfg(not(any(windows, target_os = "macos")))]
pub const NATIVE_BACKENDS: wgpu::Backends = wgpu::Backends::PRIMARY;

/// Instance using the platform's native backend. Cached: adapter enumeration
/// is otherwise repeated for every overlay.
///
/// On Wayland, pass `Some(event_loop.owned_display_handle())` on the first
/// call so wgpu can create Wayland surfaces against the live display.
pub fn instance_with_display(
    display: Option<winit::event_loop::OwnedDisplayHandle>,
) -> wgpu::Instance {
    static INSTANCE: std::sync::OnceLock<wgpu::Instance> = std::sync::OnceLock::new();
    INSTANCE
        .get_or_init(|| {
            let mut desc = match display {
                Some(handle) => wgpu::InstanceDescriptor::new_with_display_handle(Box::new(handle)),
                None => wgpu::InstanceDescriptor::new_without_display_handle(),
            };
            desc.backends = NATIVE_BACKENDS;
            wgpu::Instance::new(desc)
        })
        .clone()
}

/// Instance using the platform's native backend without a display handle.
pub fn instance() -> wgpu::Instance {
    instance_with_display(None)
}

impl GpuContext {
    /// Adapter is selected for `surface`, so the device can present to it.
    pub fn for_surface(
        instance: &wgpu::Instance,
        surface: &wgpu::Surface<'_>,
    ) -> Result<Self, String> {
        Self::for_surface_with_adapter(instance, surface, None)
    }

    /// Like [`Self::for_surface`], but reuses `adapter` when it still supports
    /// the new surface. Retaining the adapter across a parked overlay avoids a
    /// repeated adapter query (~50 ms on DX12) without retaining the device.
    pub fn for_surface_with_adapter(
        instance: &wgpu::Instance,
        surface: &wgpu::Surface<'_>,
        adapter: Option<wgpu::Adapter>,
    ) -> Result<Self, String> {
        let started = std::time::Instant::now();
        let cached = adapter
            .as_ref()
            .is_some_and(|adapter| adapter.is_surface_supported(surface));
        let mut adapter = match adapter {
            Some(adapter) if cached => adapter,
            _ => request_adapter(instance, surface)?,
        };
        let t_adapter = started.elapsed();

        let device = request_device(&adapter);
        let (device, queue) = match device {
            Ok(device) => device,
            Err(err) if !cached => return Err(err),
            Err(err) => {
                // A retained adapter may be stale after a driver reset; fall
                // back to a fresh query once.
                log::warn!("GPU device on retained adapter failed ({err}); retrying");
                adapter = request_adapter(instance, surface)?;
                request_device(&adapter)?
            }
        };

        log::info!(
            "GPU: {} [{:?}] ({}adapter {} ms, device {} ms)",
            adapter.get_info().name,
            adapter.get_info().backend,
            if cached { "cached " } else { "" },
            t_adapter.as_millis(),
            (started.elapsed() - t_adapter).as_millis()
        );
        Ok(Self {
            adapter,
            device,
            queue,
        })
    }
}

fn request_adapter(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
) -> Result<wgpu::Adapter, String> {
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(surface),
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .map_err(|e| format!("request_adapter: {e}"))
}

fn request_device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), String> {
    let required_features = adapter.features() & wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("iris"),
        required_features,
        required_limits: wgpu::Limits::default(),
        experimental_features: Default::default(),
        memory_hints: Default::default(),
        trace: wgpu::Trace::Off,
    }))
    .map_err(|e| format!("request_device: {e}"))
}
