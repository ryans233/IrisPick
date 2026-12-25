//! Platform-independent OCR for IrisPick.
//!
//! The default model is the official PaddleOCR PP-OCRv6 small detector +
//! recognizer, executed through ONNX Runtime on the CPU. No operating-system
//! OCR engine is involved, so Windows and macOS get the same weights,
//! preprocessing, decoding and result geometry.

mod assets;
mod det;
mod dict;
mod engine;
mod error;
mod geometry;
mod ort_env;
mod rec;
mod service;
mod types;

pub use assets::{MODEL_DIR_ENV, MODEL_ID, ModelPaths, discover_model_dir, model_paths};
pub use dict::{Dictionary, EXPECTED_DICT_CHARS};
pub use engine::{OcrEngine, OcrEngineConfig, default_threads};
pub use error::{OcrError, Result};
pub use service::{
    DEFAULT_IDLE_TIMEOUT, IDLE_SECS_ENV, OcrResultHandle, OcrService, OcrServiceConfig, THREADS_ENV,
};
pub use types::{OcrChar, OcrDocument, OcrLine, Point, Quad};
