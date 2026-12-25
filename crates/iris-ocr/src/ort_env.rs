//! One ONNX Runtime environment shared by both detector and recognizer.
//!
//! `ort` 2.0 requires passing an `Environment` to `Session::builder`, and only
//! one environment may be created per process.

use std::sync::{Mutex, OnceLock};

use ort::environment::Environment;

use crate::error::{OcrError, Result};

static ENVIRONMENT: OnceLock<Environment> = OnceLock::new();
static ENVIRONMENT_INIT: Mutex<()> = Mutex::new(());

pub(crate) fn environment() -> Result<&'static Environment> {
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment);
    }
    // Hold a lock so two concurrent first loads cannot both try to create the
    // process-global ONNX Runtime environment.
    let _guard = ENVIRONMENT_INIT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment);
    }
    let environment = ort::init()
        .with_name("iris-ocr")
        .build()
        .map_err(OcrError::from)?;
    let _ = ENVIRONMENT.set(environment);
    ENVIRONMENT
        .get()
        .ok_or_else(|| OcrError::Inference("failed to store ONNX Runtime environment".into()))
}
