//! Windows clipboard writer and reader: CF_DIBV5 + PNG.

use std::path::PathBuf;

use iris_core::pin::{PinImage, decode_image_bytes};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BI_BITFIELDS, BI_RGB, BITMAPV5HEADER};
use windows::Win32::System::DataExchange::{
    EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
use windows::core::PCWSTR;

const CF_DIBV5: u32 = 17;
const CF_DIB: u32 = 2;
/// 'sRGB' as an LCS type.
const LCS_SRGB: u32 = 0x7352_4742;

const CF_UNICODETEXT: u32 = 13;

/// Copy an image to the clipboard: `CF_DIBV5` plus an 8-bit PNG.
pub fn copy_image(
    hwnd: isize,
    width: u32,
    height: u32,
    rgba: &[u8],
    png: &[u8],
) -> Result<(), String> {
    let dib = dibv5(width, height, rgba);
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        OpenClipboard(Some(hwnd)).map_err(|e| format!("OpenClipboard: {e}"))?;
        let result = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
            set_bytes(CF_DIBV5, &dib)?;
            let png_format = RegisterClipboardFormatW(PCWSTR(utf16("PNG\0").as_ptr()));
            set_bytes(png_format, png)?;
            Ok(())
        })();
        let _ = windows::Win32::System::DataExchange::CloseClipboard();
        result
    }
}

fn set_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        let mem: HGLOBAL =
            GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| format!("GlobalAlloc: {e}"))?;
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            return Err("GlobalLock failed".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(mem);
        SetClipboardData(format, Some(HANDLE(mem.0)))
            .map_err(|e| format!("SetClipboardData({format}): {e}"))?;
    }
    Ok(())
}

fn dibv5(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let header_size = std::mem::size_of::<BITMAPV5HEADER>();
    let pixel_bytes = (width as usize) * (height as usize) * 4;
    let mut out = vec![0u8; header_size + pixel_bytes];

    let header = BITMAPV5HEADER {
        bV5Size: header_size as u32,
        bV5Width: width as i32,
        bV5Height: height as i32,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: pixel_bytes as u32,
        bV5XPelsPerMeter: 2835,
        bV5YPelsPerMeter: 2835,
        bV5RedMask: 0x00FF_0000,
        bV5GreenMask: 0x0000_FF00,
        bV5BlueMask: 0x0000_00FF,
        bV5AlphaMask: 0xFF00_0000,
        bV5CSType: LCS_SRGB,
        ..Default::default()
    };
    unsafe {
        std::ptr::copy_nonoverlapping(
            &header as *const BITMAPV5HEADER as *const u8,
            out.as_mut_ptr(),
            header_size,
        );
    }

    // Bottom-up BGRA. Four bytes at a time: RGBA -> BGRA is a red/blue byte
    // swap, and the row is copied upside down.
    let row = width as usize * 4;
    for y in 0..height as usize {
        let src = (height as usize - 1 - y) * row;
        let dst = header_size + y * row;
        let src = &rgba[src..src + row];
        let dst = &mut out[dst..dst + row];
        for (dst, src) in dst
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<4>().0)
        {
            let rgba = u32::from_le_bytes([src[0], src[1], src[2], src[3]]);
            let bgra =
                (rgba & 0xFF00_FF00) | ((rgba & 0x00FF_0000) >> 16) | ((rgba & 0x0000_00FF) << 16);
            dst.copy_from_slice(&bgra.to_le_bytes());
        }
    }
    out
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Clipboard backend used through [`iris_platform::Clipboard`].
pub struct WindowsClipboard;

impl iris_platform::Clipboard for WindowsClipboard {
    fn copy_image(
        &self,
        owner: Option<isize>,
        width: u32,
        height: u32,
        rgba: &[u8],
        png: &[u8],
    ) -> Result<(), String> {
        let hwnd = owner.ok_or_else(|| "clipboard needs a native owner window".to_string())?;
        copy_image(hwnd, width, height, rgba, png)
    }

    fn copy_text(&self, text: &str) -> Result<(), String> {
        copy_text(text)
    }

    fn copy_file(&self, path: &std::path::Path) -> Result<(), String> {
        let full = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let text = full.to_string_lossy();
        // DROPFILES: pFiles=20, pt=(0,0), fNC=0, fWide=1, then UTF-16 paths
        // followed by an extra NUL. Built by hand so the windows feature set
        // does not need the DROPFILES struct.
        let mut bytes = vec![0u8; 20];
        bytes[..4].copy_from_slice(&20u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
        for unit in text.encode_utf16().chain(std::iter::once(0)) {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&[0, 0]);
        unsafe {
            OpenClipboard(None).map_err(|e| format!("OpenClipboard: {e}"))?;
            let result = (|| -> Result<(), String> {
                EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
                set_bytes(u32::from(CF_HDROP.0), &bytes)
            })();
            let _ = windows::Win32::System::DataExchange::CloseClipboard();
            result
        }
    }
    fn read_text(&self) -> Result<String, String> {
        read_text()
    }

    fn read_image(&self) -> Result<PinImage, String> {
        read_image()
    }

    fn read_files(&self) -> Vec<PathBuf> {
        read_files()
    }
}

/// Read `CF_UNICODETEXT` as UTF-16LE.
pub fn read_text() -> Result<String, String> {
    use windows::Win32::System::DataExchange::CloseClipboard;
    unsafe {
        OpenClipboard(None).map_err(|e| format!("OpenClipboard: {e}"))?;
        let result = (|| -> Result<String, String> {
            let handle =
                GetClipboardData(CF_UNICODETEXT).map_err(|e| format!("GetClipboardData: {e}"))?;
            if handle.0.is_null() {
                return Err("clipboard has no text".into());
            }
            let ptr = GlobalLock(HGLOBAL(handle.0));
            if ptr.is_null() {
                return Err("GlobalLock failed".into());
            }
            let mut len = 0usize;
            let units = ptr as *const u16;
            while *units.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(units, len));
            let _ = GlobalUnlock(HGLOBAL(handle.0));
            Ok(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Copy plain text as `CF_UNICODETEXT` (UTF-16LE, NUL terminated).
pub fn copy_text(text: &str) -> Result<(), String> {
    let mut units = utf16(text);
    units.push(0);
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    unsafe {
        windows::Win32::System::DataExchange::OpenClipboard(None)
            .map_err(|e| format!("OpenClipboard: {e}"))?;
        let result = (|| -> Result<(), String> {
            windows::Win32::System::DataExchange::EmptyClipboard()
                .map_err(|e| format!("EmptyClipboard: {e}"))?;
            set_bytes(CF_UNICODETEXT, &bytes)
        })();
        let _ = windows::Win32::System::DataExchange::CloseClipboard();
        result
    }
}

/// Copy a global clipboard handle into an owned byte buffer while the
/// clipboard is open. The handle stays owned by the clipboard, never by us.
unsafe fn clipboard_bytes(handle: HANDLE) -> Option<Vec<u8>> {
    if handle.0.is_null() {
        return None;
    }
    unsafe {
        let global = HGLOBAL(handle.0);
        let len = GlobalSize(global);
        let ptr = GlobalLock(global);
        if ptr.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len).to_vec();
        let _ = GlobalUnlock(global);
        Some(bytes)
    }
}

/// Read PNG first (keeps alpha and colour profile), then CF_DIBV5/CF_DIB.
pub fn read_image() -> Result<PinImage, String> {
    let png_format = unsafe { RegisterClipboardFormatW(PCWSTR(utf16("PNG\0").as_ptr())) };
    unsafe {
        windows::Win32::System::DataExchange::OpenClipboard(None)
            .map_err(|e| format!("OpenClipboard: {e}"))?;
        let result = (|| -> Result<PinImage, String> {
            if png_format != 0
                && let Ok(handle) = GetClipboardData(png_format)
                && let Some(bytes) = clipboard_bytes(handle)
                && let Ok(image) = decode_image_bytes(&bytes)
            {
                return Ok(image);
            }
            for format in [CF_DIBV5, CF_DIB] {
                if let Ok(handle) = GetClipboardData(format)
                    && let Some(bytes) = clipboard_bytes(handle)
                    && let Ok(image) = dib_to_rgba(&bytes)
                {
                    return Ok(image);
                }
            }
            Err("clipboard has no image".into())
        })();
        let _ = windows::Win32::System::DataExchange::CloseClipboard();
        result
    }
}

/// Read CF_HDROP paths (files copied in Explorer or from another app).
pub fn read_files() -> Vec<PathBuf> {
    unsafe {
        if windows::Win32::System::DataExchange::OpenClipboard(None).is_err() {
            return Vec::new();
        }
        let files = (|| -> Vec<PathBuf> {
            let Ok(handle) = GetClipboardData(CF_HDROP.0 as u32) else {
                return Vec::new();
            };
            if handle.0.is_null() {
                return Vec::new();
            }
            let hdrop = HDROP(handle.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let mut files = Vec::new();
            for index in 0..count {
                let len = DragQueryFileW(hdrop, index, None) as usize;
                if len == 0 {
                    continue;
                }
                let mut buffer = vec![0u16; len + 1];
                let copied = DragQueryFileW(hdrop, index, Some(buffer.as_mut_slice())) as usize;
                files.push(PathBuf::from(String::from_utf16_lossy(
                    &buffer[..copied.min(len)],
                )));
            }
            DragFinish(hdrop);
            files
        })();
        let _ = windows::Win32::System::DataExchange::CloseClipboard();
        files
    }
}

fn read_u16(bytes: &[u8], at: usize) -> Result<u16, String> {
    let raw = bytes
        .get(at..at + 2)
        .ok_or_else(|| "truncated DIB header".to_string())?;
    Ok(u16::from_le_bytes([raw[0], raw[1]]))
}

fn read_u32(bytes: &[u8], at: usize) -> Result<u32, String> {
    let raw = bytes
        .get(at..at + 4)
        .ok_or_else(|| "truncated DIB header".to_string())?;
    Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
}

fn read_i32(bytes: &[u8], at: usize) -> Result<i32, String> {
    Ok(read_u32(bytes, at)? as i32)
}

/// Decode a channel from a bitfield mask (including non-byte-aligned masks).
fn masked_channel(mask: u32, pixel: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max = (mask >> shift) as u64;
    let value = ((pixel & mask) >> shift) as u64;
    ((value * 255 + max / 2) / max).min(255) as u8
}

/// 24/32bpp BI_RGB and BI_BITFIELDS DIBs, bottom-up or top-down.
fn dib_to_rgba(bytes: &[u8]) -> Result<PinImage, String> {
    let header_size = read_u32(bytes, 0)? as usize;
    if header_size < 40 {
        return Err("unsupported DIB header".into());
    }
    let width = read_i32(bytes, 4)?;
    let height = read_i32(bytes, 8)?;
    let bpp = read_u16(bytes, 14)?;
    let compression = read_u32(bytes, 16)?;
    if width <= 0 || height == 0 {
        return Err("empty DIB".into());
    }
    if bpp != 24 && bpp != 32 {
        return Err("only 24/32bpp DIBs are supported".into());
    }
    if compression != BI_RGB.0 && compression != BI_BITFIELDS.0 {
        return Err("compressed DIBs are not supported".into());
    }

    let (red_mask, green_mask, blue_mask, alpha_mask, pixels_at) = if compression == BI_BITFIELDS.0
    {
        if header_size >= 56 {
            // BITMAPV4/V5 headers carry all four masks inline.
            (
                read_u32(bytes, 40)?,
                read_u32(bytes, 44)?,
                read_u32(bytes, 48)?,
                read_u32(bytes, 52)?,
                header_size,
            )
        } else {
            // A plain BITMAPINFOHEADER is followed by three DWORD masks.
            (
                read_u32(bytes, header_size)?,
                read_u32(bytes, header_size + 4)?,
                read_u32(bytes, header_size + 8)?,
                0,
                header_size + 12,
            )
        }
    } else {
        (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0, header_size)
    };

    let w = width as usize;
    let h = height.unsigned_abs() as usize;
    let stride = (w * bpp as usize).div_ceil(32) * 4;
    let needed = pixels_at
        .checked_add(stride.checked_mul(h).ok_or("DIB is too large")?)
        .ok_or("DIB is too large")?;
    if bytes.len() < needed {
        return Err("truncated DIB pixels".into());
    }

    let mut rgba = vec![0u8; w * h * 4];
    for row in 0..h {
        let source_row = if height > 0 { h - 1 - row } else { row };
        let row_start = pixels_at + source_row * stride;
        for x in 0..w {
            let at = row_start + x * (bpp as usize / 8);
            let pixel = if bpp == 32 {
                read_u32(bytes, at)?
            } else {
                u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], 0])
            };
            let out = (row * w + x) * 4;
            rgba[out] = masked_channel(red_mask, pixel);
            rgba[out + 1] = masked_channel(green_mask, pixel);
            rgba[out + 2] = masked_channel(blue_mask, pixel);
            rgba[out + 3] = if alpha_mask == 0 {
                255
            } else {
                masked_channel(alpha_mask, pixel)
            };
        }
    }
    Ok(PinImage {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dibv5_is_bottom_up_bgra() {
        // Two rows: top red, bottom blue in RGBA order.
        let rgba = [
            255, 0, 0, 255, // top row, red
            0, 0, 255, 255, // bottom row, blue
        ];
        let out = dibv5(1, 2, &rgba);
        let header = std::mem::size_of::<BITMAPV5HEADER>();
        assert_eq!(
            &out[header..],
            &[
                255, 0, 0, 255, // bottom row first: blue becomes BGRA
                0, 0, 255, 255, // then the top red row
            ]
        );
    }

    #[test]
    fn dibv5_roundtrips_to_rgba() {
        let rgba = [255, 0, 0, 255, 0, 0, 255, 255];
        let dib = dibv5(1, 2, &rgba);
        let image = dib_to_rgba(&dib).unwrap();
        assert_eq!((image.width, image.height), (1, 2));
        assert_eq!(image.rgba, rgba);
    }
}
