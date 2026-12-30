//! Platform-neutral UI element detection.
//!
//! Both OS backends implement [`UiElementDetector`] through
//! [`DetectorHost`]; the queue, coalescing, geometry and compatibility rules
//! live here so no platform crate owns shared algorithm code.

pub mod ui_element;
pub mod ui_element_geometry;
pub mod ui_element_host;

pub use ui_element::{
    CompatLists, DetectionPolicy, DetectorConfig, ElementDetection, ElementKind,
    ElementPreferences, ElementQuery, PointCache, PointI, UiElement, UiElementDetector,
    empty_element, is_stale,
};
pub use ui_element_geometry::{RectTable, WindowCandidate, filter_snapshot};
pub use ui_element_host::{DetectorEngine, DetectorHost};
