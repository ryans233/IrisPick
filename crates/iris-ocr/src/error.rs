use thiserror::Error;

#[derive(Debug, Error)]
pub enum OcrError {
    #[error(
        "{}",
        iris_i18n::tf("invalid OCR input: {detail}", &[("detail", .0.as_str())])
    )]
    InvalidInput(String),
    #[error(
        "{}",
        iris_i18n::tf("OCR model unavailable: {detail}", &[("detail", .0.as_str())])
    )]
    ModelUnavailable(String),
    #[error(
        "{}",
        iris_i18n::tf("OCR inference failed: {detail}", &[("detail", .0.as_str())])
    )]
    Inference(String),
    #[error("{}", iris_i18n::t("OCR request cancelled"))]
    Cancelled,
    #[error(
        "{}",
        iris_i18n::tf("OCR worker unavailable: {detail}", &[("detail", .0.as_str())])
    )]
    Service(String),
}

pub type Result<T> = std::result::Result<T, OcrError>;

impl<R> From<ort::Error<R>> for OcrError {
    fn from(value: ort::Error<R>) -> Self {
        Self::Inference(value.to_string())
    }
}
