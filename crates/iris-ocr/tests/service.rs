//! End-to-end checks that need the fetched PP-OCRv6 small assets.
//! Run with:
//!   python scripts/fetch-ocr-models.py
//!   cargo test -p iris-ocr --test service -- --ignored --nocapture

use std::sync::Arc;
use std::time::Duration;

use iris_ocr::{OcrService, OcrServiceConfig};

fn fixture() -> (Vec<u8>, u32, u32) {
    let bytes = include_bytes!("data/synthetic_ui.png");
    let image = image::load_from_memory(bytes)
        .expect("fixture PNG")
        .to_rgba8();
    let (width, height) = image.dimensions();
    (image.into_raw(), width, height)
}

#[test]
#[ignore = "requires fetched PP-OCRv6 small models"]
fn service_recognizes_fixture_and_reloads_after_idle() {
    let dir = iris_ocr::discover_model_dir(None).expect("fetched OCR model directory");
    let (pixels, width, height) = fixture();
    let pixels: Arc<[u8]> = Arc::from(pixels);

    let mut config = OcrServiceConfig::new(dir);
    config.idle_timeout = Duration::from_millis(150);
    let service = OcrService::new(config);

    let first = service
        .submit(Arc::clone(&pixels), width, height)
        .wait()
        .expect("first OCR result");
    let text = first.plain_text();
    assert!(text.contains("IrisPick"), "{text}");
    assert!(text.contains("今天天气很好"), "{text}");
    assert!(first.lines.len() >= 10, "{} lines", first.lines.len());
    assert!(first.lines.iter().all(|line| !line.chars.is_empty()));
    assert!(first.lines.iter().all(|line| line.confidence > 0.5));
    assert!(service.is_engine_loaded());

    // Let the worker drop the model, then request again: this must transparently
    // reload and still return the same structured result.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while service.is_engine_loaded() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !service.is_engine_loaded(),
        "the worker should drop the engine after its idle timeout"
    );
    let second = service
        .submit(pixels, width, height)
        .wait()
        .expect("second OCR result after idle unload");
    assert_eq!(second.plain_text(), text);
    assert!(service.is_engine_loaded());
}
