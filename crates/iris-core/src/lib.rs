//! Pure-CPU core: colour math, geometry, frame contracts, masks and encoding.
//! Must stay free of OS and GPU dependencies.

pub mod annotation;
pub mod color;
pub mod color_format;
pub mod export;
pub mod frame;
pub mod geometry;
pub mod hdr;
pub mod hdr_preview;
pub mod mask;
pub mod pin;
pub mod render;

pub use annotation::Annotation;
pub use color::{
    APP_TONEMAP_FILE, ColorState, LinearRgba, SdrRgba, ToneMapSettings, app_tonemap_path,
    ensure_app_tonemap, list_tone_maps, load_app_tonemap, merge_app_tonemap, save_app_tonemap,
    tonemap_dir,
};
pub use color_format::ColorFormat;
pub use export::Crop;
pub use frame::{CapturedFrame, FrameFormat, HdrDisplayInfo, MonitorInfo};
pub use geometry::{PointF, RectF, RectI};
pub use mask::{Mask, MaskDraw, MaskRasterizer};
pub use render::{CanvasInfo, CompositeOp, MaskBlend};
