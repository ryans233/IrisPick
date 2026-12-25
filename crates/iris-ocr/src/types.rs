//! Structured OCR results shared by the engine and the UI.

use serde::{Deserialize, Serialize};

/// A point in original-image pixels, origin at the top-left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// Four corners in clockwise order, starting at the top-left.
pub type Quad = [Point; 4];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OcrChar {
    pub ch: char,
    pub quad: Quad,
    pub confidence: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub quad: Quad,
    pub confidence: f32,
    /// Character-level CTC alignment. May be empty for an externally
    /// constructed line; the built-in recognizer always fills it.
    #[serde(default)]
    pub chars: Vec<OcrChar>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct OcrDocument {
    pub width: u32,
    pub height: u32,
    pub lines: Vec<OcrLine>,
}

impl OcrDocument {
    /// Plain text for the existing copy-result UI: one recognized line per
    /// line, in the engine's reading order.
    pub fn plain_text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}
