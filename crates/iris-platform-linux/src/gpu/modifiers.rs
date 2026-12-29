//! Explicit single-plane DRM modifier capabilities for capture and import.

use std::sync::OnceLock;

use ash::vk;
use wgpu::TextureFormat;

use super::{DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR, cstr_array_contains};

pub(super) struct Layout {
    format: vk::Format,
    pub(super) modifier: u64,
    max: vk::Extent3D,
}

impl Layout {
    pub(super) fn fits(&self, width: u32, height: u32) -> bool {
        width <= self.max.width && height <= self.max.height
    }
}

pub(super) fn supported(
    instance: &ash::Instance,
    physical_device: vk::PhysicalDevice,
    vk_format: vk::Format,
    usage: vk::ImageUsageFlags,
    required: vk::ExternalMemoryFeatureFlags,
) -> impl Iterator<Item = Layout> {
    let mut count_list = vk::DrmFormatModifierPropertiesListEXT::default();
    let mut fmt_props2 = vk::FormatProperties2::default().push_next(&mut count_list);
    unsafe {
        instance.get_physical_device_format_properties2(
            physical_device,
            vk_format,
            &mut fmt_props2,
        );
    }
    let count = count_list.drm_format_modifier_count as usize;
    let mut mod_props = vec![vk::DrmFormatModifierPropertiesEXT::default(); count];
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
        .drm_format_modifier_properties(&mut mod_props);
    let mut fmt_props2 = vk::FormatProperties2::default().push_next(&mut list);
    unsafe {
        instance.get_physical_device_format_properties2(
            physical_device,
            vk_format,
            &mut fmt_props2,
        );
    }

    let required_features =
        vk::FormatFeatureFlags::SAMPLED_IMAGE | vk::FormatFeatureFlags::TRANSFER_SRC;

    mod_props.into_iter().filter_map(move |prop| {
        let modifier = prop.drm_format_modifier;
        if modifier == DRM_FORMAT_MOD_INVALID
            || prop.drm_format_modifier_plane_count != 1
            || !prop
                .drm_format_modifier_tiling_features
                .contains(required_features)
        {
            return None;
        }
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
            instance.get_physical_device_image_format_properties2(
                physical_device,
                &info,
                &mut out_props,
            )
        };

        res.ok()?;
        let max = out_props.image_format_properties.max_extent;
        ext_props
            .external_memory_properties
            .external_memory_features
            .contains(required)
            .then_some(Layout {
                format: vk_format,
                modifier,
                max,
            })
    })
}

pub(super) fn vk_format(format: TextureFormat) -> vk::Format {
    match format {
        TextureFormat::Rgb10a2Unorm => vk::Format::A2B10G10R10_UNORM_PACK32,
        TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
        TextureFormat::Bgra8Unorm => vk::Format::B8G8R8A8_UNORM,
        TextureFormat::Bgra8UnormSrgb => vk::Format::B8G8R8A8_SRGB,
        TextureFormat::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
        _ => unreachable!("unsupported DMA-BUF capture format"),
    }
}

fn importable(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    format: TextureFormat,
) -> impl Iterator<Item = Layout> {
    supported(
        instance,
        physical,
        vk_format(format),
        vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC,
        vk::ExternalMemoryFeatureFlags::IMPORTABLE,
    )
}

// The overlay may not yet exist when negotiating a PipeWire stream. Query
// physical devices without creating a second logical device. Cache only
// plain layout metadata and recheck the selected device before import.
fn discover() -> Result<Vec<Layout>, String> {
    let entry = unsafe { ash::Entry::load() }.map_err(|e| e.to_string())?;
    let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
    let info = vk::InstanceCreateInfo::default().application_info(&app);
    let instance = unsafe { entry.create_instance(&info, None) }.map_err(|e| e.to_string())?;
    let mut layouts = Vec::new();
    for pd in unsafe { instance.enumerate_physical_devices() }.unwrap_or_default() {
        let exts =
            unsafe { instance.enumerate_device_extension_properties(pd) }.unwrap_or_default();
        if ![
            ash::khr::external_memory_fd::NAME,
            ash::ext::external_memory_dma_buf::NAME,
            ash::ext::image_drm_format_modifier::NAME,
        ]
        .iter()
        .all(|ext| cstr_array_contains(&exts, ext))
        {
            continue;
        }
        for format in [
            TextureFormat::Bgra8Unorm,
            TextureFormat::Rgba8Unorm,
            TextureFormat::Rgb10a2Unorm,
        ] {
            layouts.extend(importable(&instance, pd, format));
        }
    }
    unsafe { instance.destroy_instance(None) };
    Ok(layouts)
}

pub(crate) fn pipewire_modifiers(format: TextureFormat, width: u32, height: u32) -> Vec<u64> {
    static LAYOUTS: OnceLock<Vec<Layout>> = OnceLock::new();
    let layouts = LAYOUTS.get_or_init(|| {
        discover().unwrap_or_else(|err| {
            log::debug!("Vulkan modifier discovery unavailable ({err})");
            Vec::new()
        })
    });
    let mut modifiers = Vec::new();
    for layout in layouts {
        if layout.format == vk_format(format)
            && layout.fits(width, height)
            && layout.modifier != DRM_FORMAT_MOD_LINEAR
            && !modifiers.contains(&layout.modifier)
        {
            modifiers.push(layout.modifier);
        }
    }
    modifiers
}

pub(super) fn check_import(
    device: &wgpu::hal::vulkan::Device,
    format: TextureFormat,
    modifier: u64,
    width: u32,
    height: u32,
) -> Result<(), String> {
    if importable(
        device.shared_instance().raw_instance(),
        device.raw_physical_device(),
        format,
    )
    .any(|layout| layout.modifier == modifier && layout.fits(width, height))
    {
        Ok(())
    } else {
        Err(format!(
            "no single-plane Vulkan import for {format:?} modifier {modifier:#018x}"
        ))
    }
}
