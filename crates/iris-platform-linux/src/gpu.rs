//! Vulkan DMA-BUF zero-copy allocation and `wgpu` shared-texture import.
//!
//! Uses `ash` directly against the compositor's advertised `dev_t` and DRM
//! format modifiers to allocate single-plane exportable DMA-BUFs for
//! `ext-image-copy-capture-v1` / `wlr-screencopy-unstable-v1`, and imports
//! them into `wgpu` via `wgpu::hal::vulkan::Device::texture_from_dmabuf_fd`.

use std::ffi::CStr;
use std::os::fd::{BorrowedFd, FromRawFd, OwnedFd};
use std::sync::{Mutex, mpsc};

mod normalize;
#[cfg(test)]
mod tests;

use ash::vk;
use iris_core::frame::{FrameFormat, SharedTexture};
use iris_gpu_api::{ImportedFrame, SharedTextureImporter};

pub const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
pub const DRM_FORMAT_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
pub const DRM_FORMAT_ABGR16161616F: u32 = u32::from_le_bytes(*b"AB4H");

pub const DRM_FORMAT_MOD_LINEAR: u64 = 0;
pub const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// Direct capture owns an allocation. For PipeWire the stream owns it, so
/// the importer sends the renderer handles back to the waiting capture worker.
enum DmabufPayload {
    Direct {
        fd: OwnedFd,
        drm_modifier: u64,
        stride: u64,
        offset: u64,
    },
    PipeWire(mpsc::SyncSender<ImportRequest>),
}

pub(crate) struct ImportRequest {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    reply: mpsc::SyncSender<Result<ImportedFrame, String>>,
}

impl ImportRequest {
    pub(crate) fn finish(
        self,
        result: Result<wgpu::Texture, String>,
        read: impl FnOnce() -> Result<Vec<u8>, String>,
    ) {
        let result = result.map(ImportedFrame::Texture).or_else(|reason| {
            read().map(|bytes| ImportedFrame::CpuFallback {
                bytes: bytes.into(),
                reason,
            })
        });
        let _ = self.reply.send(result);
    }
}

type SharedPayload = Mutex<Option<DmabufPayload>>;

unsafe fn close_dmabuf_payload(raw: isize) {
    // SAFETY: wrap_payload allocated exactly one box per SharedTexture.
    unsafe { drop(Box::from_raw(raw as *mut SharedPayload)) };
}

fn wrap_payload(payload: DmabufPayload, format: FrameFormat) -> SharedTexture {
    let raw = Box::into_raw(Box::new(Mutex::new(Some(payload)))) as isize;
    unsafe { SharedTexture::from_raw(raw, close_dmabuf_payload, format) }
}

pub(crate) fn pipewire_texture(
    format: FrameFormat,
) -> (SharedTexture, mpsc::Receiver<ImportRequest>) {
    // Rendezvous with the worker. Dropping an unused frame wakes it, and an
    // expired offer can never access a buffer already returned to PipeWire.
    let (tx, rx) = mpsc::sync_channel(0);
    (wrap_payload(DmabufPayload::PipeWire(tx), format), rx)
}

/// Wrap an exported DMA-BUF fd and its single-plane layout into an
/// OS-independent [`SharedTexture`].
pub fn wrap_dmabuf_shared_texture(
    fd: OwnedFd,
    drm_modifier: u64,
    stride: u64,
    offset: u64,
    format: FrameFormat,
) -> SharedTexture {
    wrap_payload(
        DmabufPayload::Direct {
            fd,
            drm_modifier,
            stride,
            offset,
        },
        format,
    )
}

/// Imports a single-plane Linux DMA-BUF into a `wgpu::Texture` on Vulkan.
pub struct LinuxImporter;

impl SharedTextureImporter for LinuxImporter {
    fn import(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: SharedTexture,
        width: u32,
        height: u32,
    ) -> Result<ImportedFrame, String> {
        let raw = shared.raw();
        if raw == 0 {
            return Err("empty DMA-BUF payload".into());
        }
        // SAFETY: both Linux capture paths exclusively use wrap_payload.
        let payload = unsafe { &*(raw as *const SharedPayload) }
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .ok_or("DMA-BUF already consumed")?;
        let imported = match payload {
            DmabufPayload::Direct {
                fd,
                drm_modifier,
                stride,
                offset,
            } => {
                let format = match shared.format() {
                    FrameFormat::Rgba16FloatScRgb => wgpu::TextureFormat::Rgba16Float,
                    FrameFormat::Bgra8Srgb => wgpu::TextureFormat::Bgra8UnormSrgb,
                };
                ImportedFrame::Texture(import_dmabuf(
                    device,
                    fd,
                    (width, height),
                    format,
                    drm_modifier,
                    stride,
                    offset,
                )?)
            }
            DmabufPayload::PipeWire(tx) => {
                let (reply, rx) = mpsc::sync_channel(1);
                tx.send(ImportRequest {
                    device: device.clone(),
                    queue: queue.clone(),
                    reply,
                })
                .map_err(|_| "PipeWire frame expired before import")?;
                // A stalled driver must not pin the UI thread. The worker still
                // owns the buffer and waits for GPU completion on its own.
                rx.recv_timeout(std::time::Duration::from_secs(10))
                    .map_err(|err| format!("PipeWire import: {err}"))??
            }
        };
        crate::service::record_import(matches!(imported, ImportedFrame::Texture(_)));
        Ok(imported)
    }
}

pub(crate) fn import_pipewire(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    fd: BorrowedFd<'_>,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    stride: u64,
    offset: u64,
) -> Result<wgpu::Texture, String> {
    let fd = fd
        .try_clone_to_owned()
        .map_err(|e| format!("duplicate PipeWire DMA-BUF: {e}"))?;
    let plane = import_dmabuf(
        device,
        fd,
        size,
        format,
        DRM_FORMAT_MOD_LINEAR,
        stride,
        offset,
    )?;
    normalize::normalize(device, queue, &plane)
}

fn import_dmabuf(
    device: &wgpu::Device,
    fd: OwnedFd,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    drm_modifier: u64,
    stride: u64,
    offset: u64,
) -> Result<wgpu::Texture, String> {
    if !device
        .features()
        .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
    {
        return Err("Vulkan DMA-BUF imports unavailable on the renderer device".into());
    }
    if width.max(height) > device.limits().max_texture_dimension_2d {
        return Err("DMA-BUF exceeds renderer texture size limit".into());
    }
    let hal_device = unsafe { device.as_hal::<wgpu::hal::vulkan::Api>() }
        .ok_or_else(|| "device has no Vulkan hal".to_string())?;

    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let hal_desc = wgpu::hal::TextureDescriptor {
        label: Some("shared-dmabuf-frame"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUses::RESOURCE | wgpu::TextureUses::COPY_SRC,
        memory_flags: wgpu::hal::MemoryFlags::empty(),
        view_formats: Vec::new(),
    };
    let hal_texture =
        unsafe { hal_device.texture_from_dmabuf_fd(fd, &hal_desc, drm_modifier, stride, offset) }
            .map_err(|err| format!("texture_from_dmabuf_fd: {err}"))?;

    let desc = wgpu::TextureDescriptor {
        label: Some("shared-dmabuf-frame"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    };
    // Passing both RESOURCE and COPY_SRC maps to VK_IMAGE_LAYOUT_GENERAL,
    // preserving compositor-written contents (UNINITIALIZED would discard
    // them on tiled/DCC drivers like RADV).
    let texture = unsafe {
        device.create_texture_from_hal::<wgpu::hal::vulkan::Api>(
            hal_texture,
            &desc,
            wgpu::TextureUses::RESOURCE | wgpu::TextureUses::COPY_SRC,
        )
    };
    Ok(texture)
}

/// Offered `(drm_fourcc, modifiers)` pair from a Wayland capture session.
#[derive(Clone, Debug)]
pub struct DmabufOffer {
    pub format: u32,
    pub modifiers: Vec<u64>,
}

/// Exported DMA-BUF allocation bound to a temporary Vulkan image + memory.
///
/// Keep this struct alive until the compositor finishes writing the frame; the
/// exported `OwnedFd` keeps the kernel backing object alive afterwards for the
/// `wgpu` import.
pub struct AllocatedDmabuf {
    pub fd: Option<OwnedFd>,
    pub drm_format: u32,
    pub modifier: u64,
    pub stride: u64,
    pub offset: u64,
    pub frame_format: FrameFormat,
    image: vk::Image,
    memory: vk::DeviceMemory,
    device: ash::Device,
}

impl AllocatedDmabuf {
    /// Borrow the exported DMA-BUF fd while this allocation is alive.
    pub fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.fd.as_ref().expect("DMA-BUF fd still owned").as_fd()
    }

    /// Convert the exported buffer into an owned [`SharedTexture`] and destroy
    /// the allocator-side Vulkan handles.
    pub(crate) fn into_shared_texture(mut self) -> SharedTexture {
        debug_assert_ne!(self.drm_format, DRM_FORMAT_XRGB8888);
        let fd = self.fd.take().expect("DMA-BUF fd still owned");
        wrap_dmabuf_shared_texture(
            fd,
            self.modifier,
            self.stride,
            self.offset,
            self.frame_format,
        )
    }
}

impl Drop for AllocatedDmabuf {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

/// Reusable minimal Vulkan device used strictly to allocate exportable
/// single-plane DMA-BUFs matching the compositor's DRM device.
pub struct DmabufAllocator {
    _entry: ash::Entry,
    instance: ash::Instance,
    physical_device: vk::PhysicalDevice,
    device: ash::Device,
    external_memory_fd: ash::khr::external_memory_fd::Device,
    drm_modifier_ext: ash::ext::image_drm_format_modifier::Device,
    matched_dev_t: Option<u64>,
    mem_props: vk::PhysicalDeviceMemoryProperties,
}

impl Drop for DmabufAllocator {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

fn cstr_array_contains(props: &[vk::ExtensionProperties], target: &CStr) -> bool {
    props.iter().any(|prop| {
        let name = unsafe { CStr::from_ptr(prop.extension_name.as_ptr()) };
        name == target
    })
}

fn physical_device_matches_dev_t(
    instance: &ash::Instance,
    physical_device: vk::PhysicalDevice,
    target_dev_t: u64,
) -> bool {
    let mut drm_props = vk::PhysicalDeviceDrmPropertiesEXT::default();
    let mut props2 = vk::PhysicalDeviceProperties2::default().push_next(&mut drm_props);
    unsafe { instance.get_physical_device_properties2(physical_device, &mut props2) };
    let primary = if drm_props.has_primary != 0 {
        Some(libc::makedev(drm_props.primary_major as _, drm_props.primary_minor as _) as u64)
    } else {
        None
    };
    let render = if drm_props.has_render != 0 {
        Some(libc::makedev(drm_props.render_major as _, drm_props.render_minor as _) as u64)
    } else {
        None
    };
    primary == Some(target_dev_t) || render == Some(target_dev_t)
}

fn format_mapping(drm_fourcc: u32, want_hdr: bool) -> Option<(u8, vk::Format, FrameFormat)> {
    match drm_fourcc {
        DRM_FORMAT_ABGR16161616F if want_hdr => Some((
            0,
            vk::Format::R16G16B16A16_SFLOAT,
            FrameFormat::Rgba16FloatScRgb,
        )),
        DRM_FORMAT_ARGB8888 => Some((1, vk::Format::B8G8R8A8_SRGB, FrameFormat::Bgra8Srgb)),
        DRM_FORMAT_XRGB8888 => Some((2, vk::Format::B8G8R8A8_SRGB, FrameFormat::Bgra8Srgb)),
        _ => None,
    }
}

/// Rank and filter offered modifiers for a candidate format, placing
/// `DRM_FORMAT_MOD_LINEAR` first when present and excluding
/// `DRM_FORMAT_MOD_INVALID`.
pub(crate) fn rank_modifiers(offered: &[u64], supported_single_plane: &[u64]) -> Vec<u64> {
    let mut out = Vec::new();
    // The allocator always sends an explicit modifier. An implicit-only
    // offer cannot authorize an arbitrary explicit layout.
    for &modifier in supported_single_plane {
        if modifier != DRM_FORMAT_MOD_INVALID && offered.contains(&modifier) {
            out.push(modifier);
        }
    }
    out.sort_by_key(|&m| u8::from(m != DRM_FORMAT_MOD_LINEAR));
    out
}

impl DmabufAllocator {
    pub fn new(target_dev_t: Option<u64>) -> Result<Self, String> {
        let entry = unsafe { ash::Entry::load() }.map_err(|err| format!("load vulkan: {err}"))?;
        let app_info = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let instance_info = vk::InstanceCreateInfo::default().application_info(&app_info);
        let instance = unsafe { entry.create_instance(&instance_info, None) }
            .map_err(|err| format!("vkCreateInstance: {err}"))?;

        let result = (|| {
            let devices = unsafe { instance.enumerate_physical_devices() }
                .map_err(|err| format!("enumerate_physical_devices: {err}"))?;
            let required_exts = [
                ash::khr::external_memory_fd::NAME,
                ash::ext::external_memory_dma_buf::NAME,
                ash::ext::image_drm_format_modifier::NAME,
            ];

            let mut fallback: Option<(vk::PhysicalDevice, u32)> = None;
            let mut chosen: Option<(vk::PhysicalDevice, u32)> = None;

            for pd in devices {
                let exts = unsafe { instance.enumerate_device_extension_properties(pd) }
                    .unwrap_or_default();
                if !required_exts
                    .iter()
                    .all(|ext| cstr_array_contains(&exts, ext))
                {
                    continue;
                }
                let qf = unsafe { instance.get_physical_device_queue_family_properties(pd) };
                let Some(queue_family_index) = qf
                    .iter()
                    .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                    .or_else(|| {
                        qf.iter()
                            .position(|q| q.queue_flags.contains(vk::QueueFlags::TRANSFER))
                    })
                    .map(|idx| idx as u32)
                else {
                    continue;
                };

                if let Some(dev_t) = target_dev_t {
                    if cstr_array_contains(&exts, ash::ext::physical_device_drm::NAME)
                        && physical_device_matches_dev_t(&instance, pd, dev_t)
                    {
                        chosen = Some((pd, queue_family_index));
                        break;
                    }
                    continue;
                }

                let props = unsafe { instance.get_physical_device_properties(pd) };
                let is_hw = matches!(
                    props.device_type,
                    vk::PhysicalDeviceType::DISCRETE_GPU | vk::PhysicalDeviceType::INTEGRATED_GPU
                );
                if is_hw && chosen.is_none() {
                    chosen = Some((pd, queue_family_index));
                } else if fallback.is_none() {
                    fallback = Some((pd, queue_family_index));
                }
            }

            let (physical_device, queue_family_index) = chosen
                .or(fallback)
                .ok_or_else(|| "no Vulkan device supports DMA-BUF modifier export".to_string())?;

            let priorities = [1.0f32];
            let queue_info = [vk::DeviceQueueCreateInfo::default()
                .queue_family_index(queue_family_index)
                .queue_priorities(&priorities)];
            let ext_ptrs: Vec<*const libc::c_char> =
                required_exts.iter().map(|ext| ext.as_ptr()).collect();
            let device_info = vk::DeviceCreateInfo::default()
                .queue_create_infos(&queue_info)
                .enabled_extension_names(&ext_ptrs);
            let device = unsafe { instance.create_device(physical_device, &device_info, None) }
                .map_err(|err| format!("vkCreateDevice: {err}"))?;

            let external_memory_fd = ash::khr::external_memory_fd::Device::new(&instance, &device);
            let drm_modifier_ext =
                ash::ext::image_drm_format_modifier::Device::new(&instance, &device);
            let mem_props =
                unsafe { instance.get_physical_device_memory_properties(physical_device) };

            Ok((
                physical_device,
                device,
                external_memory_fd,
                drm_modifier_ext,
                target_dev_t,
                mem_props,
            ))
        })();

        match result {
            Ok((
                physical_device,
                device,
                external_memory_fd,
                drm_modifier_ext,
                matched_dev_t,
                mem_props,
            )) => Ok(Self {
                _entry: entry,
                instance,
                physical_device,
                device,
                external_memory_fd,
                drm_modifier_ext,
                matched_dev_t,
                mem_props,
            }),
            Err(err) => {
                unsafe { instance.destroy_instance(None) };
                Err(err)
            }
        }
    }

    pub fn matches_device(&self, target_dev_t: Option<u64>) -> bool {
        match (self.matched_dev_t, target_dev_t) {
            (Some(a), Some(b)) => a == b,
            (None, None) => true,
            _ => false,
        }
    }

    fn supported_single_plane_modifiers(
        &self,
        vk_format: vk::Format,
        width: u32,
        height: u32,
        usage: vk::ImageUsageFlags,
    ) -> Vec<u64> {
        let mut count_list = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut fmt_props2 = vk::FormatProperties2::default().push_next(&mut count_list);
        unsafe {
            self.instance.get_physical_device_format_properties2(
                self.physical_device,
                vk_format,
                &mut fmt_props2,
            );
        }
        let count = count_list.drm_format_modifier_count as usize;
        if count == 0 {
            return Vec::new();
        }
        let mut mod_props = vec![vk::DrmFormatModifierPropertiesEXT::default(); count];
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
            .drm_format_modifier_properties(&mut mod_props);
        let mut fmt_props2 = vk::FormatProperties2::default().push_next(&mut list);
        unsafe {
            self.instance.get_physical_device_format_properties2(
                self.physical_device,
                vk_format,
                &mut fmt_props2,
            );
        }

        let required_features =
            vk::FormatFeatureFlags::SAMPLED_IMAGE | vk::FormatFeatureFlags::TRANSFER_SRC;
        let mut supported = Vec::new();
        for prop in mod_props {
            if prop.drm_format_modifier_plane_count != 1 {
                continue;
            }
            if !prop
                .drm_format_modifier_tiling_features
                .contains(required_features)
            {
                continue;
            }
            if self.modifier_exportable(vk_format, width, height, usage, prop.drm_format_modifier) {
                supported.push(prop.drm_format_modifier);
            }
        }
        supported
    }

    fn modifier_exportable(
        &self,
        vk_format: vk::Format,
        width: u32,
        height: u32,
        usage: vk::ImageUsageFlags,
        modifier: u64,
    ) -> bool {
        let mut drm_info = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
            .drm_format_modifier(modifier)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let mut ext_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(vk_format)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(usage)
            .push_next(&mut drm_info)
            .push_next(&mut ext_info);

        let mut ext_props = vk::ExternalImageFormatProperties::default();
        let mut out_props = vk::ImageFormatProperties2::default().push_next(&mut ext_props);
        let res = unsafe {
            self.instance.get_physical_device_image_format_properties2(
                self.physical_device,
                &info,
                &mut out_props,
            )
        };
        if res.is_err() {
            return false;
        }
        let max = out_props.image_format_properties.max_extent;
        let ext = ext_props.external_memory_properties;
        width <= max.width
            && height <= max.height
            && ext
                .external_memory_features
                .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
    }

    fn find_memory_type(&self, type_bits: u32, required: vk::MemoryPropertyFlags) -> Option<u32> {
        let count = self.mem_props.memory_type_count as usize;
        // Prefer device-local memory for true GPU zero-copy.
        self.mem_props.memory_types[..count]
            .iter()
            .enumerate()
            .filter(|(i, ty)| type_bits & (1 << i) != 0 && ty.property_flags.contains(required))
            .min_by_key(|(_, ty)| {
                !ty.property_flags
                    .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
            })
            .map(|(i, _)| i as u32)
    }

    /// Allocate one exportable single-plane DMA-BUF matching one of the
    /// compositor's offered `(drm_fourcc, modifiers)` entries.
    pub fn allocate(
        &self,
        width: u32,
        height: u32,
        offers: &[DmabufOffer],
        want_hdr: bool,
    ) -> Result<AllocatedDmabuf, String> {
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err("invalid Wayland DMA-BUF dimensions".into());
        }
        let mut candidates: Vec<(u8, u32, vk::Format, FrameFormat, &[u64])> = offers
            .iter()
            .filter_map(|offer| {
                format_mapping(offer.format, want_hdr).map(|(prio, vk_fmt, frame_fmt)| {
                    (
                        prio,
                        offer.format,
                        vk_fmt,
                        frame_fmt,
                        offer.modifiers.as_slice(),
                    )
                })
            })
            .collect();
        candidates.sort_by_key(|(prio, ..)| *prio);
        if candidates.is_empty() {
            return Err("no supported DMA-BUF format offered".into());
        }

        let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC;
        let mut last_err = String::from("no exportable single-plane DMA-BUF modifier matched");

        for (_, drm_format, vk_format, frame_format, offered_mods) in candidates {
            let supported = self.supported_single_plane_modifiers(vk_format, width, height, usage);
            let ranked = rank_modifiers(offered_mods, &supported);
            for modifier in ranked {
                // XRGB's unused high byte cannot be copied into an alpha
                // channel. Only a linear buffer can be normalized on the CPU.
                if drm_format == DRM_FORMAT_XRGB8888 && modifier != DRM_FORMAT_MOD_LINEAR {
                    continue;
                }
                match self.try_allocate_with_modifier(
                    width,
                    height,
                    drm_format,
                    vk_format,
                    frame_format,
                    usage,
                    modifier,
                    vk::MemoryPropertyFlags::empty(),
                ) {
                    Ok(alloc) => return Ok(alloc),
                    Err(err) => {
                        log::debug!(
                            "DMA-BUF alloc failed (fourcc=0x{drm_format:08x} mod=0x{modifier:016x}): {err}"
                        );
                        last_err = err;
                    }
                }
            }
        }
        Err(last_err)
    }

    #[allow(clippy::too_many_arguments)]
    fn try_allocate_with_modifier(
        &self,
        width: u32,
        height: u32,
        drm_format: u32,
        vk_format: vk::Format,
        frame_format: FrameFormat,
        usage: vk::ImageUsageFlags,
        modifier: u64,
        required_memory: vk::MemoryPropertyFlags,
    ) -> Result<AllocatedDmabuf, String> {
        let modifiers = [modifier];
        let mut mod_list =
            vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(&modifiers);
        let mut ext_image = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let image_info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk_format)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut ext_image)
            .push_next(&mut mod_list);

        let image = unsafe { self.device.create_image(&image_info, None) }
            .map_err(|err| format!("vkCreateImage: {err}"))?;

        let req = unsafe { self.device.get_image_memory_requirements(image) };
        let Some(mem_type_index) = self.find_memory_type(req.memory_type_bits, required_memory)
        else {
            unsafe { self.device.destroy_image(image, None) };
            return Err("no compatible memory type".into());
        };

        let mut export_info = vk::ExportMemoryAllocateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let mut dedicated_info = vk::MemoryDedicatedAllocateInfo::default().image(image);
        let alloc_info = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(mem_type_index)
            .push_next(&mut export_info)
            .push_next(&mut dedicated_info);

        let memory = match unsafe { self.device.allocate_memory(&alloc_info, None) } {
            Ok(mem) => mem,
            Err(err) => {
                unsafe { self.device.destroy_image(image, None) };
                return Err(format!("vkAllocateMemory: {err}"));
            }
        };

        if let Err(err) = unsafe { self.device.bind_image_memory(image, memory, 0) } {
            unsafe {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }
            return Err(format!("vkBindImageMemory: {err}"));
        }

        let mut mod_props = vk::ImageDrmFormatModifierPropertiesEXT::default();
        if let Err(err) = unsafe {
            self.drm_modifier_ext
                .get_image_drm_format_modifier_properties(image, &mut mod_props)
        } {
            unsafe {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }
            return Err(format!("get_image_drm_format_modifier_properties: {err}"));
        }

        let subresource = vk::ImageSubresource::default()
            .aspect_mask(vk::ImageAspectFlags::MEMORY_PLANE_0_EXT)
            .mip_level(0)
            .array_layer(0);
        let layout = unsafe { self.device.get_image_subresource_layout(image, subresource) };
        if mod_props.drm_format_modifier != modifier
            || layout.offset > u64::from(u32::MAX)
            || layout.row_pitch > u64::from(u32::MAX)
            || layout.row_pitch < u64::from(width) * frame_format.bytes_per_pixel() as u64
        {
            unsafe {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }
            return Err("invalid Wayland DMA-BUF plane layout".into());
        }

        let fd_info = vk::MemoryGetFdInfoKHR::default()
            .memory(memory)
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let raw_fd = match unsafe { self.external_memory_fd.get_memory_fd(&fd_info) } {
            Ok(fd) => fd,
            Err(err) => {
                unsafe {
                    self.device.destroy_image(image, None);
                    self.device.free_memory(memory, None);
                }
                return Err(format!("vkGetMemoryFdKHR: {err}"));
            }
        };
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };

        Ok(AllocatedDmabuf {
            fd: Some(fd),
            drm_format,
            modifier: mod_props.drm_format_modifier,
            stride: layout.row_pitch,
            offset: layout.offset,
            frame_format,
            image,
            memory,
            device: self.device.clone(),
        })
    }
}

#[cfg(test)]
mod allocator_tests {
    use super::*;

    #[test]
    fn ranks_linear_modifier_first_and_filters_invalid() {
        let offered = [0x0200_0000_0000_0001u64, DRM_FORMAT_MOD_LINEAR];
        let supported = [0x0200_0000_0000_0001u64, 0x9999u64, DRM_FORMAT_MOD_LINEAR];
        let ranked = rank_modifiers(&offered, &supported);
        assert_eq!(
            ranked,
            vec![DRM_FORMAT_MOD_LINEAR, 0x0200_0000_0000_0001u64]
        );

        let implicit = [DRM_FORMAT_MOD_INVALID];
        assert!(rank_modifiers(&implicit, &[0x42, DRM_FORMAT_MOD_LINEAR]).is_empty());
        assert!(rank_modifiers(&[], &supported).is_empty());
        assert_eq!(
            rank_modifiers(
                &[DRM_FORMAT_MOD_INVALID, 0x42],
                &[0x42, DRM_FORMAT_MOD_LINEAR]
            ),
            vec![0x42]
        );
    }

    #[test]
    fn maps_hdr_only_when_requested() {
        assert!(format_mapping(DRM_FORMAT_ABGR16161616F, false).is_none());
        assert_eq!(
            format_mapping(DRM_FORMAT_ABGR16161616F, true).map(|(_, _, fmt)| fmt),
            Some(FrameFormat::Rgba16FloatScRgb)
        );
        assert!(
            format_mapping(DRM_FORMAT_ARGB8888, false).unwrap().0
                < format_mapping(DRM_FORMAT_XRGB8888, false).unwrap().0
        );
    }
}
