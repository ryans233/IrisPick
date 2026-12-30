//! Monitor enumeration, DXGI HDR metadata and the system SDR white point.

use std::mem::size_of;

use iris_core::frame::{HdrCaptureEncoding, HdrDisplayInfo, MonitorInfo};
use iris_core::geometry::RectI;
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
    QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, IDXGIFactory6, IDXGIOutput6,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use windows::core::BOOL;
use windows::core::Interface;

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor),
            LPARAM(&mut handles as *mut Vec<HMONITOR> as isize),
        );
    }

    let factory = dxgi_factory();

    handles
        .iter()
        .enumerate()
        .filter_map(|(i, hmon)| describe(*hmon, i as u32, factory.as_ref()))
        .collect()
}

/// Factory used by enumeration. Creating it is cheap; enumerating every
/// adapter/output is not, so the hotkey path describes only its target.
fn dxgi_factory() -> Option<IDXGIFactory1> {
    unsafe { CreateDXGIFactory1::<IDXGIFactory6>() }
        .ok()
        .and_then(|f| f.cast::<IDXGIFactory1>().ok())
}

pub fn monitor_at_cursor() -> Option<MonitorInfo> {
    let mut pt = Default::default();
    unsafe { GetCursorPos(&mut pt).ok()? };
    let target = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let factory = dxgi_factory();
    describe(target, 0, factory.as_ref())
}

unsafe extern "system" fn enum_monitor(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
    list.push(hmon);
    BOOL(1)
}

fn describe(hmon: HMONITOR, id: u32, factory: Option<&IDXGIFactory1>) -> Option<MonitorInfo> {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let ok = unsafe { GetMonitorInfoW(hmon, &mut mi as *mut _ as *mut MONITORINFO) };
    if !ok.as_bool() {
        return None;
    }

    let device_name = utf16z(&mi.szDevice);
    let scale = {
        let mut dx = 96u32;
        let mut dy = 96u32;
        match unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) } {
            Ok(()) => dx as f32 / 96.0,
            Err(_) => 1.0,
        }
    };

    let (adapter_luid, hdr) = factory
        .and_then(|f| find_output(f, hmon, &device_name))
        .unwrap_or((0, None));

    Some(MonitorInfo {
        id,
        device_name,
        bounds_phys: rect_i(mi.monitorInfo.rcMonitor),
        work_phys: rect_i(mi.monitorInfo.rcWork),
        scale,
        hdr,
        native_handle: hmon.0 as isize,
        adapter_luid,
    })
}

fn rect_i(r: RECT) -> RectI {
    RectI::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// Find the DXGI output owning `hmon`; returns the adapter LUID and HDR info.
fn find_output(
    factory: &IDXGIFactory1,
    hmon: HMONITOR,
    device_name: &str,
) -> Option<(u64, Option<HdrDisplayInfo>)> {
    let mut i = 0u32;
    loop {
        let adapter = match unsafe { factory.EnumAdapters1(i) } {
            Ok(a) => a,
            Err(_) => return None,
        };
        let luid = unsafe { adapter.GetDesc1() }
            .map(|d| luid_to_u64(d.AdapterLuid))
            .unwrap_or(0);

        let mut j = 0u32;
        loop {
            let output = match unsafe { adapter.EnumOutputs(j) } {
                Ok(o) => o,
                Err(_) => break,
            };
            let desc = match unsafe { output.GetDesc() } {
                Ok(d) => d,
                Err(_) => {
                    j += 1;
                    continue;
                }
            };
            if desc.Monitor.0 == hmon.0 {
                let hdr = output
                    .cast::<IDXGIOutput6>()
                    .ok()
                    .and_then(|o6| unsafe { o6.GetDesc1() }.ok())
                    .and_then(|d1| {
                        if d1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
                            Some(HdrDisplayInfo {
                                max_nits: d1.MaxLuminance,
                                max_full_frame_nits: d1.MaxFullFrameLuminance,
                                min_nits: d1.MinLuminance,
                                sdr_white_nits: query_sdr_white_level(device_name).unwrap_or(200.0),
                                unit_nits: iris_core::color::NITS_PER_SCRGB_UNIT,
                                capture_encoding: HdrCaptureEncoding::LinearSrgb,
                            })
                        } else {
                            None
                        }
                    });
                return Some((luid, hdr));
            }
            j += 1;
        }
        i += 1;
    }
}

/// `DISPLAYCONFIG_SDR_WHITE_LEVEL.SDRWhiteLevel` is `nits * 1000 / 80`.
pub fn query_sdr_white_level(device_name: &str) -> Option<f32> {
    unsafe {
        let mut npath = 0u32;
        let mut nmode = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut npath, &mut nmode).0 != 0 {
            return None;
        }

        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); npath as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nmode as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut npath,
            paths.as_mut_ptr(),
            &mut nmode,
            modes.as_mut_ptr(),
            None,
        )
        .0 != 0
        {
            return None;
        }

        for path in paths.iter().take(npath as usize) {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            source.header.adapterId = path.sourceInfo.adapterId;
            source.header.id = path.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 {
                continue;
            }
            if !utf16z(&source.viewGdiDeviceName).eq_ignore_ascii_case(device_name) {
                continue;
            }

            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
            white.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
            white.header.adapterId = path.targetInfo.adapterId;
            white.header.id = path.targetInfo.id;
            if DisplayConfigGetDeviceInfo(&mut white.header) == 0 {
                return Some(white.SDRWhiteLevel as f32 * 80.0 / 1000.0);
            }
        }
        None
    }
}

pub fn luid_to_u64(luid: windows::Win32::Foundation::LUID) -> u64 {
    ((luid.HighPart as u32 as u64) << 32) | luid.LowPart as u64
}

pub fn utf16z(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_terminates_at_nul() {
        let buf = [b'A' as u16, b'B' as u16, 0, b'C' as u16];
        assert_eq!(utf16z(&buf), "AB");
    }
}
