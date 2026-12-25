//! The synchronous PP-OCRv6 small engine: detection then recognition.

use std::path::Path;

use crate::assets::{ModelPaths, model_paths};
use crate::det::Detector;
use crate::dict::Dictionary;
use crate::error::{OcrError, Result};
use crate::rec::Recognizer;
use crate::types::OcrDocument;

#[derive(Clone, Debug)]
pub struct OcrEngineConfig {
    /// ONNX Runtime intra-op threads for each model session.
    pub threads: usize,
}

impl Default for OcrEngineConfig {
    fn default() -> Self {
        Self {
            threads: default_threads(),
        }
    }
}

/// A conservative starting point: half of the logical CPUs, capped at four.
/// This is a policy knob, not a promise about every machine.
pub fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map(|count| (count.get() / 2).clamp(1, 4))
        .unwrap_or(2)
}

pub struct OcrEngine {
    detector: Detector,
    recognizer: Recognizer,
    paths: ModelPaths,
}

impl OcrEngine {
    pub fn load(model_dir: &Path, config: &OcrEngineConfig) -> Result<Self> {
        let paths = model_paths(model_dir)?;
        let threads = config.threads.max(1);
        let dictionary = Dictionary::load(&paths.dict)?;
        let detector = Detector::load(&paths.det, threads)?;
        let recognizer = Recognizer::load(&paths.rec, dictionary, threads)?;
        Ok(Self {
            detector,
            recognizer,
            paths,
        })
    }

    pub fn model_dir(&self) -> &Path {
        &self.paths.dir
    }

    /// Recognize one sRGB RGBA8 image. Returns a structured document with
    /// line and character boxes in original-image pixels.
    pub fn recognize(&mut self, rgba: &[u8], width: u32, height: u32) -> Result<OcrDocument> {
        self.recognize_cancellable(rgba, width, height, &|| false)
    }

    pub fn recognize_cancellable(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<OcrDocument> {
        let expected = width as usize * height as usize * 4;
        if width == 0
            || height == 0
            || rgba.len() < expected
            || expected / 4 != width as usize * height as usize
        {
            return Err(OcrError::InvalidInput(format!(
                "expected at least {expected} RGBA bytes for {width}x{height}, got {}",
                rgba.len()
            )));
        }
        if cancelled() {
            return Err(OcrError::Cancelled);
        }

        let boxes = self.detector.detect(rgba, width, height, cancelled)?;
        let mut lines = Vec::with_capacity(boxes.len());
        for detected in boxes {
            if cancelled() {
                return Err(OcrError::Cancelled);
            }
            if let Some(line) =
                self.recognizer
                    .recognize_rect(rgba, width, height, &detected.rect)?
            {
                lines.push(line);
            }
        }
        if cancelled() {
            return Err(OcrError::Cancelled);
        }
        Ok(OcrDocument {
            width,
            height,
            lines,
        })
    }
}
