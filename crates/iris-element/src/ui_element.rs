//! Window/UI element detection seam.
//!
//! The UI never imports an OS module: it submits a screen-space point and gets
//! back the window or accessibility element under it. Rectangles are physical
//! screen pixels with exclusive right/bottom edges, matching [`RectI`].
//!
//! The Windows implementation uses a session snapshot of top-level windows,
//! MSAA `accHitTest` descent for ordinary apps, `ChildWindowFromPoint` for
//! compatibility cases, and a captured rectangle table for menus/popups.

use iris_core::geometry::RectI;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointI {
    pub x: i32,
    pub y: i32,
}

/// Which refiner produced a hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    /// Top-level window only (no finer element, or window-only mode).
    Window,
    /// Accessibility-tree descendant (MSAA/`IAccessible` on Windows, AT-SPI on
    /// Linux).
    Accessible,
    /// Win32 child window.
    ChildWindow,
    /// Rectangle from a captured menu/popup item.
    MenuItem,
}

impl ElementKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Window => iris_i18n::t("window"),
            Self::Accessible => iris_i18n::t("accessible"),
            Self::ChildWindow => iris_i18n::t("child window"),
            Self::MenuItem => iris_i18n::t("menu item"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiElement {
    pub rect: RectI,
    pub kind: ElementKind,
    pub process: String,
    pub class: String,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementQuery {
    /// Window/element under the point (mouse move).
    Hit(PointI),
    /// Parent of the current element (wheel up).
    Parent(PointI),
    /// Innermost child at the point (wheel down).
    Child(PointI),
}

impl ElementQuery {
    pub fn point(self) -> PointI {
        match self {
            Self::Hit(p) | Self::Parent(p) | Self::Child(p) => p,
        }
    }
    /// Coalescing bucket for the async request queue.
    pub fn bucket(self) -> u8 {
        match self {
            Self::Hit(_) => 0,
            Self::Parent(_) => 1,
            Self::Child(_) => 2,
        }
    }
}

/// Cached refined rectangle: `(native window id, screen rect)`.
pub type PointCache = Option<(isize, RectI)>;

/// Tuning values shared by all backends. Defaults are measured constants;
/// a macOS backend can override any of them.
#[derive(Debug, Clone)]
pub struct DetectionPolicy {
    pub time_limit: Duration,
    pub retry_cooldown: Duration,
    pub poll_interval: Duration,
    pub max_depth: usize,
    pub node_limit: usize,
    pub browser_second_hit: bool,
}

impl Default for DetectionPolicy {
    fn default() -> Self {
        Self {
            time_limit: Duration::from_millis(300),
            retry_cooldown: Duration::from_secs(1),
            poll_interval: Duration::from_millis(1),
            max_depth: 30,
            node_limit: 512,
            browser_second_hit: true,
        }
    }
}

/// Textual compatibility lists, kept as data so a new backend can replace
/// them without duplicating the filtering code.
#[derive(Debug, Clone, Copy)]
pub struct CompatLists {
    pub browser_processes: &'static [&'static str],
    pub child_only_processes: &'static [&'static str],
    pub child_only_classes: &'static [&'static str],
    pub desktop_classes: &'static [&'static str],
    pub ignored_classes: &'static [&'static str],
}

impl Default for CompatLists {
    fn default() -> Self {
        Self {
            browser_processes: &[
                "chrome.exe",
                "msedge.exe",
                "firefox.exe",
                "brave.exe",
                "chromium.exe",
                "opera.exe",
                "vivaldi.exe",
                "360chrome.exe",
                "360chrome_x64.exe",
                "qqbrowser.exe",
                "sogouexplorer.exe",
                "baidubrowser.exe",
                "ucbrowser.exe",
                "edgewebview2.exe",
                "electron.exe",
            ],
            child_only_processes: &[
                "unity.exe",
                "epicgameslauncher.exe",
                "mybase.exe",
                "snap.hutao.exe",
                "goldendict.exe",
                "openshot-qt.exe",
                "qgis-bin.exe",
            ],
            child_only_classes: &["yong_input"],
            desktop_classes: &["workera", "workerw", "progman"],
            ignored_classes: &["sg_ichat_main_wnd"],
        }
    }
}

impl CompatLists {
    pub fn is_browser(&self, process: &str) -> bool {
        contains_lower(self.browser_processes, process)
    }
    pub fn is_child_only(&self, process: &str, class: &str) -> bool {
        contains_lower(self.child_only_processes, process)
            || contains_lower(self.child_only_classes, class)
    }
    pub fn is_desktop(&self, process: &str, class: &str) -> bool {
        process.eq_ignore_ascii_case("explorer.exe") && contains_lower(self.desktop_classes, class)
    }
    pub fn is_ignored(&self, class: &str) -> bool {
        contains_lower(self.ignored_classes, class)
    }
}

fn contains_lower(list: &[&str], value: &str) -> bool {
    list.iter().any(|entry| value.eq_ignore_ascii_case(entry))
}

/// Empty result used when a backend cannot refine a point.
pub fn empty_element() -> UiElement {
    UiElement {
        rect: RectI::default(),
        kind: ElementKind::Window,
        process: String::new(),
        class: String::new(),
        title: String::new(),
    }
}

/// True when a newer result for the same point has already arrived.
pub fn is_stale(result: &ElementDetection, point: PointI, sequence: u64) -> bool {
    result.sequence < sequence || result.query.point() != point
}

/// One completed detection. `sequence` lets callers discard stale results.
#[derive(Debug, Clone)]
pub struct ElementDetection {
    pub element: UiElement,
    pub query: ElementQuery,
    pub sequence: u64,
    /// Milliseconds the request spent in the queue.
    pub queue_wait_ms: u64,
    /// Milliseconds spent in the platform detector itself.
    pub detection_ms: u64,
}

/// Platform-resolved user preferences for element detection.
///
/// The composition root maps runtime settings to these capability flags so
/// shared UI code never branches on the target OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementPreferences {
    /// Whether element detection is available at all.
    pub enabled: bool,
    /// Start a capture with control-level refinement instead of window-only.
    pub controls: bool,
    /// Platform accessibility refinement (for example Windows UIA) opt-in.
    pub refine: bool,
    /// Query the element under the cursor on show before any pointer move.
    pub prefetch_initial_hit: bool,
}

impl Default for ElementPreferences {
    fn default() -> Self {
        Self {
            enabled: true,
            controls: true,
            refine: false,
            prefetch_initial_hit: false,
        }
    }
}

/// Per-session detector settings. Call [`UiElementDetector::configure`] when a
/// new screenshot session starts (the snapshot is session-level).
#[derive(Debug, Clone)]
pub struct DetectorConfig {
    /// Skip all refinement: report the top-level window rectangle only.
    pub only_window: bool,
    /// Native handles to exclude from the snapshot (our own overlay windows).
    pub excluded: Vec<isize>,
    /// Element detection is enabled; `false` makes queries return no element.
    pub enabled: bool,
    /// Platform accessibility refinement (Windows UIA); opt-in because coarse
    /// UIA nodes can override a finer MSAA hit and then stick via the point
    /// cache.
    pub refine: bool,
}

impl Default for DetectorConfig {
    fn default() -> Self {
        Self {
            only_window: false,
            excluded: Vec::new(),
            enabled: true,
            refine: false,
        }
    }
}

/// Async element detector. Requests are coalesced by kind inside the backend:
/// only the newest `Hit` (and, separately, newest `Parent`/`Child`) survives.
/// Results are delivered through [`Self::take_results`] so callers can apply
/// them on their UI thread without a callback re-entering window state.
pub trait UiElementDetector: Send + Sync {
    fn configure(&self, config: DetectorConfig);
    fn request(&self, query: ElementQuery);
    fn take_results(&self) -> Vec<ElementDetection>;
    /// Drop point/refinement caches without rebuilding the window snapshot.
    fn reset_cache(&self);
    /// Drop platform control/accessibility refinement resources without
    /// rebuilding the window snapshot. Queued requests are treated as
    /// window-only until the next [`Self::configure`]. Default is a no-op.
    fn release_controls(&self) {}
}
