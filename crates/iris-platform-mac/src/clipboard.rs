//! NSPasteboard image writer/reader.

use std::path::PathBuf;

use iris_core::pin::{PinImage, decode_image_bytes};
use iris_platform::Clipboard;
use objc2_app_kit::{
    NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeString,
};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};

pub struct MacClipboard;

impl Clipboard for MacClipboard {
    fn copy_image(
        &self,
        _owner: Option<isize>,
        _width: u32,
        _height: u32,
        _rgba: &[u8],
        png: &[u8],
    ) -> Result<(), String> {
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        let types = unsafe { NSArray::arrayWithObject(NSPasteboardTypePNG) };
        unsafe { pasteboard.declareTypes_owner(&types, None) };
        let data = unsafe { NSData::dataWithBytes_length(png.as_ptr().cast(), png.len() as _) };
        if !pasteboard.setData_forType(Some(&data), unsafe { NSPasteboardTypePNG }) {
            return Err("NSPasteboard setData(PNG) failed".into());
        }
        Ok(())
    }

    fn read_image(&self) -> Result<PinImage, String> {
        let pasteboard = NSPasteboard::generalPasteboard();
        let data = pasteboard
            .dataForType(unsafe { NSPasteboardTypePNG })
            .ok_or_else(|| "clipboard has no PNG image".to_string())?;
        decode_image_bytes(&data.to_vec())
    }

    fn read_files(&self) -> Vec<PathBuf> {
        let pasteboard = NSPasteboard::generalPasteboard();
        let Some(urls) = pasteboard.stringForType(unsafe { NSPasteboardTypeFileURL }) else {
            return Vec::new();
        };
        urls.to_string()
            .lines()
            .filter_map(|line| {
                let url = NSURL::URLWithString(&NSString::from_str(line))?;
                url.path().map(|path| PathBuf::from(path.to_string()))
            })
            .collect()
    }

    fn read_text(&self) -> Result<String, String> {
        let pasteboard = NSPasteboard::generalPasteboard();
        unsafe {
            pasteboard
                .stringForType(NSPasteboardTypeString)
                .map(|text| text.to_string())
                .ok_or_else(|| "clipboard has no text".to_string())
        }
    }
    fn copy_text(&self, text: &str) -> Result<(), String> {
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        let types = unsafe { NSArray::arrayWithObject(NSPasteboardTypeString) };
        unsafe { pasteboard.declareTypes_owner(&types, None) };
        if !pasteboard
            .setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
        {
            return Err("NSPasteboard setString failed".into());
        }
        Ok(())
    }

    fn copy_file(&self, path: &std::path::Path) -> Result<(), String> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let Some(absolute) = url.absoluteString() else {
            return Err(iris_i18n::t("Failed to build file URL").into());
        };
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        let types = unsafe { NSArray::arrayWithObject(NSPasteboardTypeFileURL) };
        unsafe { pasteboard.declareTypes_owner(&types, None) };
        if !pasteboard.setString_forType(&absolute, unsafe { NSPasteboardTypeFileURL }) {
            return Err("NSPasteboard setString(FileURL) failed".into());
        }
        Ok(())
    }
}
