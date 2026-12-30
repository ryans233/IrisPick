//! Window/UI element detection on Windows.
//!
//! Uses a session snapshot of top-level windows in Z
//! order, MSAA `accHitTest` descent for ordinary apps, `ChildWindowFromPoint`
//! for compatibility cases, and a captured rectangle table for menus/popups.
//! All COM calls happen on one worker thread initialised for MTA.

use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use std::time::{Duration, Instant};

use iris_core::geometry::RectI;
use iris_element::{
    CompatLists, DetectionPolicy, DetectorConfig, DetectorEngine, DetectorHost, ElementDetection,
    ElementKind, ElementQuery, PointCache, PointI, RectTable, UiElement, UiElementDetector,
    WindowCandidate, filter_snapshot,
};
use windows::Win32::Foundation::{CloseHandle, HMODULE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ScreenToClient,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::ProcessStatus::K32GetModuleBaseNameW;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};
use windows::Win32::System::Variant::{
    ClearVariantArray, VARIANT, VT_DISPATCH, VT_I4, VariantClear,
};
use windows::Win32::UI::Accessibility::{
    AccessibleChildren, AccessibleObjectFromWindow, CUIAutomation, IAccessible, IUIAutomation,
    IUIAutomationElement, IUIAutomationTreeWalker, ROLE_SYSTEM_MENUITEM, ROLE_SYSTEM_MENUPOPUP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChildWindowFromPoint, EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow,
    GetParent, GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsHungAppWindow, IsWindow, IsWindowVisible, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SendMessageTimeoutW, WM_NULL, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, Interface};

const OBJID_WINDOW: u32 = 0;
const OBJID_CLIENT: u32 = (-4i32) as u32; // OBJID_CLIENT
const CHILDID_SELF: i32 = 0;

/// Win32 menu windows use this hard-coded class name.
const MENU_CLASS: &str = "#32768";
/// `WS_POPUP` with neither `WS_BORDER` nor `WS_DLGFRAME` (borderless popup).
const BORDERLESS_POPUP_MASK: u32 = 0x80C00000;
const BORDERLESS_POPUP_VALUE: u32 = 0x80000000;
/// `STATE_SYSTEM_INVISIBLE | STATE_SYSTEM_OFFSCREEN`.
const MSAA_HIDDEN_STATE: i32 = 0x18000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refiner {
    Msaa,
    Hwnd,
    Menu,
}

impl Refiner {
    fn kind(self) -> ElementKind {
        match self {
            Self::Msaa => ElementKind::Accessible,
            Self::Hwnd => ElementKind::ChildWindow,
            Self::Menu => ElementKind::MenuItem,
        }
    }
}

/// One entry in the session snapshot. Only the worker thread touches it.
struct WinElement {
    hwnd: isize,
    rect: RectI,
    refiner: Refiner,
    process: String,
    class: String,
    title: String,
    desktop: bool,
    /// 0 = unchecked, 1 = failed/cooling down, 2 = alive verified.
    state: u8,
    deadline: Instant,
    /// Cached root `IAccessible` for the window (refreshed on failure).
    acc: Option<IAccessible>,
    /// Deepest accessible node from the last hit (for wheel-up navigation).
    hit_acc: Option<IAccessible>,
    /// Current UIA node for wheel parent/child stepping.
    uia_elem: Option<IUIAutomationElement>,
    menu_rects: RectTable,
    max_depth: usize,
    node_limit: usize,
}

impl WinElement {
    fn degrade(&mut self, cooldown: Duration) {
        self.state = 1;
        self.deadline = Instant::now() + cooldown;
        self.acc = None;
        self.hit_acc = None;
        self.uia_elem = None;
    }
}

/// Windows backend: the async scheduler lives in the shared host.
pub struct WindowsUiDetector {
    host: DetectorHost<WindowsEngine>,
}

impl WindowsUiDetector {
    pub fn new() -> Self {
        Self {
            host: DetectorHost::with_factory(WindowsEngine::default),
        }
    }
}

impl Default for WindowsUiDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl UiElementDetector for WindowsUiDetector {
    fn configure(&self, config: DetectorConfig) {
        self.host.configure(config);
    }

    fn request(&self, query: ElementQuery) {
        self.host.request(query);
    }

    fn take_results(&self) -> Vec<ElementDetection> {
        self.host.take_results()
    }

    fn reset_cache(&self) {
        self.host.reset_cache();
    }

    fn release_controls(&self) {
        self.host.release_controls();
    }
}

#[derive(Default)]
struct WindowsEngine {
    elements: Vec<WinElement>,
    virtual_desktop: RectI,
    /// Overlay window to ignore when UIA reports the element under the cursor.
    exclude_hwnd: isize,
    prewarmed: HashSet<isize>,
    policy: DetectionPolicy,
    /// Windows-only UIA refinement is opt-in; MSAA/Win32 stay the default path.
    win_uia: bool,
    lists: CompatLists,
}

impl DetectorEngine for WindowsEngine {
    fn init_thread(&mut self) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn shutdown_thread(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }

    fn rebuild(&mut self, config: &DetectorConfig, policy: &DetectionPolicy) {
        self.rebuild_impl(config, policy);
    }

    fn detect(
        &mut self,
        query: ElementQuery,
        cache: &mut PointCache,
        config: &DetectorConfig,
        policy: &DetectionPolicy,
    ) -> Option<UiElement> {
        if !config.enabled {
            return None;
        }
        self.policy = policy.clone();
        self.win_uia = config.refine;
        self.detect_impl(query, cache, config.only_window)
    }

    fn reset_cache(&mut self) {}
}

impl WindowsEngine {
    fn rebuild_impl(&mut self, config: &DetectorConfig, policy: &DetectionPolicy) {
        self.policy = policy.clone();
        let started = Instant::now();
        self.elements.clear();
        self.exclude_hwnd = config
            .excluded
            .iter()
            .copied()
            .find(|hwnd| *hwnd != 0)
            .unwrap_or(0);
        self.virtual_desktop = virtual_desktop_rect();

        self.prewarm_browser();
        let mut hwnds = Vec::new();
        unsafe {
            let _ = EnumWindows(
                Some(collect_hwnd),
                LPARAM(&mut hwnds as *mut Vec<isize> as isize),
            );
        }
        let mut candidates = Vec::new();
        for hwnd in hwnds {
            if hwnd == 0 {
                continue;
            }
            let handle = hwnd_from(hwnd);
            unsafe {
                let ex_style = GetWindowLongW(handle, GWL_EXSTYLE) as u32;
                let mut cloaked: i32 = 0;
                let _ = DwmGetWindowAttribute(
                    handle,
                    DWMWA_CLOAKED,
                    &mut cloaked as *mut i32 as *mut c_void,
                    size_of::<i32>() as u32,
                );
                candidates.push(WindowCandidate {
                    id: hwnd as u64,
                    rect: window_rect(handle),
                    class: class_name(handle),
                    process: process_name(handle),
                    title: window_title(handle),
                    visible: IsWindowVisible(handle).as_bool(),
                    transparent: ex_style & WS_EX_TRANSPARENT.0 != 0,
                    cloaked: cloaked != 0,
                });
            }
        }
        let candidates = filter_snapshot(
            candidates,
            self.virtual_desktop,
            &config.excluded,
            &self.lists,
        );
        for candidate in candidates {
            let hwnd = candidate.id as isize;
            let (refiner, desktop) = if self
                .lists
                .is_child_only(&candidate.process, &candidate.class)
            {
                (Refiner::Hwnd, false)
            } else if self.lists.is_desktop(&candidate.process, &candidate.class) {
                (Refiner::Hwnd, true)
            } else {
                (Refiner::Msaa, false)
            };
            self.elements.push(WinElement {
                hwnd,
                rect: candidate.rect,
                refiner,
                process: candidate.process,
                class: candidate.class,
                title: candidate.title,
                desktop,
                state: 0,
                deadline: Instant::now(),
                acc: None,
                hit_acc: None,
                uia_elem: None,
                max_depth: policy.max_depth,
                node_limit: policy.node_limit,
                menu_rects: RectTable::new(candidate.rect),
            });
        }
        self.capture_menus();
        log::debug!(
            "ui detector snapshot: {} windows in {} ms",
            self.elements.len(),
            started.elapsed().as_millis()
        );
    }

    /// Chromium only builds its accessibility tree after a client asks for it.
    fn prewarm_browser(&mut self) {
        if self.prewarmed.len() > 32 {
            self.prewarmed.clear();
        }
        let hwnd = unsafe { GetForegroundWindow() }.0 as isize;
        if hwnd == 0 || !self.prewarmed.insert(hwnd) {
            return;
        }
        let process = process_name(hwnd_from(hwnd)).to_ascii_lowercase();
        if !self.lists.is_browser(&process) {
            self.prewarmed.remove(&hwnd);
            return;
        }
        let Some(acc) = accessible_from(hwnd_from(hwnd), OBJID_CLIENT) else {
            log::debug!("failed to get IAccessible for browser window {hwnd:x}");
            return;
        };
        let self_variant = child_variant(CHILDID_SELF);
        let _ = unsafe { acc.get_accName(&self_variant) };
    }

    /// Second pass: menus and borderless browser popups get a one-shot table of
    /// MSAA item rectangles so the highlight can shrink to a single item.
    fn capture_menus(&mut self) {
        let mut updates = Vec::new();
        for (index, element) in self.elements.iter().enumerate() {
            let style = unsafe { GetWindowLongW(hwnd_from(element.hwnd), GWL_STYLE) as u32 };
            let popup = style & BORDERLESS_POPUP_MASK == BORDERLESS_POPUP_VALUE;
            let is_menu = element.class == MENU_CLASS || (popup && is_browser(&element.process));
            if !is_menu {
                continue;
            }
            let mut table = RectTable::new(element.rect);
            for rect in menu_rectangles(
                hwnd_from(element.hwnd),
                element.rect,
                self.policy.node_limit,
            ) {
                table.add(rect);
            }
            if table.len() >= 2 {
                updates.push((index, table));
            }
        }
        for (index, rects) in updates {
            self.elements[index].refiner = Refiner::Menu;
            self.elements[index].menu_rects = rects;
            self.elements[index].acc = None;
            self.elements[index].hit_acc = None;
            self.elements[index].uia_elem = None;
        }
    }

    fn detect_impl(
        &mut self,
        query: ElementQuery,
        cache: &mut PointCache,
        only_window: bool,
    ) -> Option<UiElement> {
        let point = query.point();
        let index = self
            .elements
            .iter()
            .position(|e| e.rect.contains(point.x, point.y))?;
        let now = Instant::now();
        let cooldown = self.policy.retry_cooldown;
        if self.elements[index].refiner != Refiner::Menu && now >= self.elements[index].deadline {
            let element = &mut self.elements[index];
            let alive = element_alive(element)
                && contains_rect(window_rect(hwnd_from(element.hwnd)), element.rect);
            if alive {
                element.state = 2;
            } else {
                element.degrade(cooldown);
            }
        }

        let base = self.elements[index].rect;
        let mut rect = base;
        let can_refine = !only_window
            && self.elements[index].state != 1
            && Instant::now() >= self.elements[index].deadline;
        if can_refine {
            rect = match query {
                ElementQuery::Hit(_) => self.refine_hit(index, point, base, cache, true),
                ElementQuery::Child(_) => self.refine_child(index, point, base, cache),
                ElementQuery::Parent(_) => self.refine_parent(index, point, base, cache),
            };
        }
        if self.elements[index].desktop {
            let work_area = work_area(point);
            let clamped = rect.intersect(&work_area);
            if clamped.contains(point.x, point.y) {
                rect = clamped;
            }
        }

        let element = &self.elements[index];
        let kind = if can_refine {
            element.refiner.kind()
        } else {
            ElementKind::Window
        };
        Some(UiElement {
            rect,
            kind,
            process: element.process.clone(),
            class: element.class.clone(),
            title: element.title.clone(),
        })
    }

    /// Return the finest rectangle under the point, with point caching and the
    /// 300 ms guard from the original implementation.
    fn refine_hit(
        &mut self,
        index: usize,
        point: PointI,
        base: RectI,
        cache: &mut PointCache,
        use_cache: bool,
    ) -> RectI {
        if use_cache && let Some((hwnd, cached)) = *cache {
            if hwnd == self.elements[index].hwnd && cached.contains(point.x, point.y) {
                return cached;
            }
            *cache = None;
        }
        let cooldown = self.policy.retry_cooldown;
        let time_limit = self.policy.time_limit;
        let (max_depth, node_limit) = (self.policy.max_depth, self.policy.node_limit);
        let use_uia = self.win_uia;
        let element = &mut self.elements[index];
        let started = Instant::now();
        let mut uia_node: Option<IUIAutomationElement> = None;
        let found = match element.refiner {
            Refiner::Msaa => {
                let mut msaa = msaa_hit(element, point);
                // OBJID_WINDOW can expose only a shallow tree; the client
                // object often carries the real controls.
                if msaa
                    .as_ref()
                    .is_none_or(|rect| area(*rect) * 10 >= area(base) * 9)
                {
                    msaa = accessible_from(hwnd_from(element.hwnd), OBJID_CLIENT)
                        .and_then(|client| {
                            msaa_descend(element, client, point, max_depth, node_limit)
                        })
                        .or(msaa);
                }
                // For browsers, repeat the same hit and keep the smaller
                // rectangle when childCount > 0.
                if is_browser(&element.process) && msaa.is_some_and(|rect| area(rect) < area(base))
                {
                    let first = msaa;
                    element.acc = None;
                    let second = msaa_hit(element, point);
                    msaa = match (first, second) {
                        (Some(a), Some(b)) => Some(if area(b) < area(a) { b } else { a }),
                        (a, b) => a.or(b),
                    };
                }
                // UIA is rooted at the window (not the desktop point hit) so
                // the overlay cannot shadow it; keep the finer node for wheel
                // parent/child stepping.
                match (
                    msaa,
                    if use_uia {
                        uia_hit_in_window(element.hwnd, point)
                    } else {
                        None
                    },
                ) {
                    (Some(a), Some((b, node))) if area(b) < area(a) => {
                        uia_node = Some(node);
                        Some(b)
                    }
                    (Some(a), _) => Some(a),
                    (None, Some((b, node))) => {
                        uia_node = Some(node);
                        Some(b)
                    }
                    (None, None) => None,
                }
            }
            Refiner::Hwnd => child_hit(hwnd_from(element.hwnd), point),
            Refiner::Menu => menu_hit(element, point),
        };
        element.uia_elem = uia_node;
        let too_slow = element.refiner == Refiner::Msaa && started.elapsed() > time_limit;
        let Some(hit) = found else {
            if element.refiner == Refiner::Msaa {
                element.degrade(cooldown);
            }
            return base;
        };
        if too_slow {
            element.degrade(cooldown);
            return base;
        }
        let hit = hit.intersect(&base);
        if hit.is_empty() || !hit.contains(point.x, point.y) || is_whole_window(hit, base) {
            if element.refiner == Refiner::Msaa {
                element.degrade(cooldown);
            }
            return base;
        }
        *cache = Some((element.hwnd, hit));
        hit
    }

    fn refine_child(
        &mut self,
        index: usize,
        point: PointI,
        base: RectI,
        cache: &mut PointCache,
    ) -> RectI {
        let use_uia = self.win_uia;
        let rect = match self.elements[index].refiner {
            Refiner::Hwnd => child_hit_deep(hwnd_from(self.elements[index].hwnd), point)
                .unwrap_or(self.refine_hit(index, point, base, cache, false)),
            _ => self.refine_hit(index, point, base, cache, false),
        };
        if self.elements[index].refiner == Refiner::Msaa {
            let current = cache.map(|(_, rect)| rect).unwrap_or(rect);
            if let Some(next) = msaa_child(&mut self.elements[index], point, current) {
                let clipped = next.intersect(&base);
                if !clipped.is_empty() && clipped.contains(point.x, point.y) {
                    *cache = Some((self.elements[index].hwnd, clipped));
                    return clipped;
                }
            }
            if use_uia {
                let hwnd = self.elements[index].hwnd;
                let node = self.elements[index]
                    .uia_elem
                    .clone()
                    .or_else(|| uia_hit_in_window(hwnd, point).map(|(_, node)| node));
                if let Some((rect, node)) = node.and_then(|node| uia_child(&node, point, current)) {
                    let element = &mut self.elements[index];
                    element.uia_elem = Some(node);
                    *cache = Some((element.hwnd, rect));
                    return rect;
                }
            }
        }
        *cache = Some((self.elements[index].hwnd, rect));
        rect
    }

    fn refine_parent(
        &mut self,
        index: usize,
        point: PointI,
        base: RectI,
        cache: &mut PointCache,
    ) -> RectI {
        let use_uia = self.win_uia;
        let desktop = self.virtual_desktop;
        let current = cache
            .map(|(_, rect)| rect)
            .unwrap_or(self.elements[index].rect);
        if self.elements[index].refiner == Refiner::Msaa {
            let hwnd = self.elements[index].hwnd;
            // Wheel-up uses MSAA accParent and skips same-rect ancestors.
            let msaa = msaa_parent(&mut self.elements[index], current)
                .map(|rect| rect.intersect(&base))
                .filter(|rect| {
                    !rect.is_empty()
                        && rect.contains(point.x, point.y)
                        && area(*rect) > area(current)
                });
            if let Some(rect) = msaa {
                *cache = Some((hwnd, rect));
                return rect;
            }
            // UIA walker is only a fallback when MSAA has no more ancestors.
            if use_uia {
                let node = self.elements[index]
                    .uia_elem
                    .clone()
                    .or_else(|| uia_hit_in_window(hwnd, point).map(|(_, node)| node));
                if let Some(node) = node
                    && let Some((rect, parent)) = uia_step_parent(hwnd, Some(node), point, base)
                {
                    self.elements[index].uia_elem = Some(parent);
                    *cache = Some((hwnd, rect));
                    return rect;
                }
            }
            // Window is the top of the accessibility tree; show the whole
            // desktop as the final level, then stay there.
            if area(current) <= area(base) * 11 / 10 {
                *cache = Some((hwnd, desktop));
                return desktop;
            }
            return current;
        }
        let element = &mut self.elements[index];
        let parent = match element.refiner {
            Refiner::Msaa => None,
            Refiner::Hwnd => {
                let Ok(parent) = (unsafe { GetParent(hwnd_from(element.hwnd)) }) else {
                    return base;
                };
                if parent.0.is_null() {
                    None
                } else {
                    Some(window_rect(parent))
                }
            }
            Refiner::Menu => menu_parent(element, cache.map(|(_, r)| r).unwrap_or(element.rect)),
        };
        let Some(parent) = parent else {
            return base;
        };
        let clipped = parent.intersect(&base);
        if clipped.is_empty() || !clipped.contains(point.x, point.y) {
            return base;
        }
        *cache = Some((element.hwnd, clipped));
        clipped
    }
}

fn area(rect: RectI) -> i64 {
    rect.area()
}

/// A refined node that covers nearly the whole window is not a useful element;
/// let the window rect win instead of caching a coarse pane.
fn is_whole_window(rect: RectI, base: RectI) -> bool {
    rect.w >= base.w.saturating_sub(16) && rect.h >= base.h.saturating_sub(16)
}

fn contains_rect(outer: RectI, inner: RectI) -> bool {
    outer.contains_rect(inner)
}

fn hwnd_from(value: isize) -> HWND {
    HWND(value as *mut c_void)
}

fn is_browser(process: &str) -> bool {
    CompatLists::default().is_browser(process)
}

unsafe extern "system" fn collect_hwnd(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<isize>) };
    list.push(hwnd.0 as isize);
    BOOL(1)
}

fn virtual_desktop_rect() -> RectI {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        RectI::new(x, y, w.max(0), h.max(0))
    }
}

fn work_area(point: PointI) -> RectI {
    unsafe {
        let monitor = MonitorFromPoint(
            POINT {
                x: point.x,
                y: point.y,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return virtual_desktop_rect();
        }
        rect_from_win32(info.rcWork)
    }
}

fn rect_from_win32(rc: RECT) -> RectI {
    RectI::new(
        rc.left,
        rc.top,
        (rc.right - rc.left).max(0),
        (rc.bottom - rc.top).max(0),
    )
}

/// DWM visual bounds, falling back to `GetWindowRect`.
fn window_rect(hwnd: HWND) -> RectI {
    unsafe {
        let mut rc = RECT::default();
        let dwm = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rc as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        );
        if dwm.is_err() || rc.left > rc.right || rc.top > rc.bottom {
            let _ = GetWindowRect(hwnd, &mut rc);
        }
        rect_from_win32(rc)
    }
}

fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 200];
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())])
}

fn window_title(hwnd: HWND) -> String {
    let mut buffer = [0u16; 512];
    let length = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())])
}

fn process_name(hwnd: HWND) -> String {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let Ok(process) = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid)
        else {
            return String::new();
        };
        let mut buffer = [0u16; 260];
        let length = K32GetModuleBaseNameW(process, Option::<HMODULE>::None, &mut buffer);
        let _ = CloseHandle(process);
        if length == 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())])
    }
}

fn element_alive(element: &WinElement) -> bool {
    if element.refiner == Refiner::Menu {
        return true;
    }
    let hwnd = hwnd_from(element.hwnd);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != GetCurrentProcessId() {
            if IsHungAppWindow(hwnd).as_bool() {
                return false;
            }
            let mut result: usize = 0;
            let sent = SendMessageTimeoutW(
                hwnd,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_BLOCK | SMTO_ABORTIFHUNG,
                50,
                Some(&mut result),
            );
            if sent.0 == 0 {
                return false;
            }
        }
    }
    true
}

fn child_variant(child_id: i32) -> VARIANT {
    let mut variant = VARIANT::default();
    unsafe {
        let inner = &mut *variant.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = child_id;
    }
    variant
}

fn variant_i32(variant: &VARIANT) -> Option<i32> {
    unsafe {
        let inner = &*variant.Anonymous.Anonymous;
        if inner.vt == VT_I4 {
            return Some(inner.Anonymous.lVal);
        }
    }
    None
}

fn accessible_from(hwnd: HWND, object_id: u32) -> Option<IAccessible> {
    unsafe {
        let mut raw: *mut c_void = null_mut();
        AccessibleObjectFromWindow(hwnd, object_id, &IAccessible::IID, &mut raw).ok()?;
        if raw.is_null() {
            return None;
        }
        Some(IAccessible::from_raw(raw))
    }
}

fn acc_location(acc: &IAccessible, child: &VARIANT) -> Option<RectI> {
    let mut left = 0i32;
    let mut top = 0i32;
    let mut width = 0i32;
    let mut height = 0i32;
    unsafe {
        acc.accLocation(&mut left, &mut top, &mut width, &mut height, child)
            .ok()?
    };
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(RectI::new(left, top, width, height))
}

fn uia_rect(element: &IUIAutomationElement) -> Option<RectI> {
    let rc = unsafe { element.CurrentBoundingRectangle() }.ok()?;
    let rect = RectI::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top);
    (!rect.is_empty()).then_some(rect)
}

fn uia_walker() -> Option<IUIAutomationTreeWalker> {
    let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }.ok()?;
    unsafe { uia.RawViewWalker() }.ok()
}

/// Start from the window's own UIA root rather than the desktop point hit:
/// our always-on-top overlay would otherwise be the only element returned.
fn uia_hit_in_window(hwnd: isize, point: PointI) -> Option<(RectI, IUIAutomationElement)> {
    let walker = uia_walker()?;
    let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }.ok()?;
    let mut current = unsafe { uia.ElementFromHandle(hwnd_from(hwnd)) }.ok()?;
    let mut best = uia_rect(&current)?;
    if !best.contains(point.x, point.y) {
        return None;
    }
    for _ in 0..30 {
        let Ok(mut child) = (unsafe { walker.GetFirstChildElement(&current) }) else {
            break;
        };
        let mut chosen: Option<IUIAutomationElement> = None;
        let mut chosen_rect = best;
        for _ in 0..128 {
            if let Some(rect) = uia_rect(&child)
                && rect.contains(point.x, point.y)
                && area(rect) < area(chosen_rect)
            {
                chosen_rect = rect;
                chosen = Some(child.clone());
            }
            let Ok(next) = (unsafe { walker.GetNextSiblingElement(&child) }) else {
                break;
            };
            child = next;
        }
        match chosen {
            Some(node) => {
                current = node;
                best = chosen_rect;
            }
            None => break,
        }
    }
    Some((best, current))
}

/// One wheel-up step: initialize from the window's tree if needed, then take
/// exactly one UIA parent (staying inside this window).
fn uia_step_parent(
    hwnd: isize,
    node: Option<IUIAutomationElement>,
    point: PointI,
    base: RectI,
) -> Option<(RectI, IUIAutomationElement)> {
    let (current_rect, current) = match node {
        Some(node) => (uia_rect(&node)?, node),
        None => uia_hit_in_window(hwnd, point)?,
    };
    let walker = uia_walker()?;
    let mut node = current;
    // Skip ancestors sharing the child's rectangle, but keep genuinely
    // larger containers: Firefox's document often extends a few pixels past
    // the DWM frame, so compare the intersection with the window rectangle.
    for _ in 0..10 {
        let parent = unsafe { walker.GetParentElement(&node) }.ok()?;
        let rect = uia_rect(&parent)?.intersect(&base);
        if rect.contains(point.x, point.y) && area(rect) > area(current_rect) {
            return Some((rect, parent));
        }
        node = parent;
    }
    None
}

fn uia_child(
    current: &IUIAutomationElement,
    point: PointI,
    current_rect: RectI,
) -> Option<(RectI, IUIAutomationElement)> {
    let walker = uia_walker()?;
    let Ok(mut child) = (unsafe { walker.GetFirstChildElement(current) }) else {
        return None;
    };
    let mut best: Option<(RectI, IUIAutomationElement)> = None;
    for _ in 0..128 {
        if let Some(rect) = uia_rect(&child)
            && rect.contains(point.x, point.y)
            && area(rect) < area(current_rect)
            && best
                .as_ref()
                .is_none_or(|(known, _)| area(rect) < area(*known))
        {
            best = Some((rect, child.clone()));
        }
        let Ok(next) = (unsafe { walker.GetNextSiblingElement(&child) }) else {
            break;
        };
        child = next;
    }
    best
}

/// MSAA descent: `VT_DISPATCH` replaces the current accessible, `VT_I4` is a
/// integer child whose rectangle must still contain the cursor.
fn msaa_hit(element: &mut WinElement, point: PointI) -> Option<RectI> {
    if !element.rect.contains(point.x, point.y) {
        return None;
    }
    let acc = match element.acc.clone() {
        Some(acc) => acc,
        None => {
            let acc = accessible_from(hwnd_from(element.hwnd), OBJID_WINDOW)?;
            element.acc = Some(acc.clone());
            acc
        }
    };
    let (max_depth, node_limit) = (element.max_depth, element.node_limit);
    msaa_descend(element, acc, point, max_depth, node_limit)
}

fn msaa_descend(
    element: &mut WinElement,
    mut acc: IAccessible,
    point: PointI,
    max_depth: usize,
    node_limit: usize,
) -> Option<RectI> {
    for _ in 0..max_depth {
        let mut hit = match unsafe { acc.accHitTest(point.x, point.y) } {
            Ok(hit) => hit,
            Err(_) => {
                // Some nodes refuse hit testing; walk their children instead.
                if let Some(deep) = msaa_deepest(&acc, point, node_limit) {
                    element.hit_acc = Some(acc.clone());
                    return Some(deep);
                }
                let own = child_variant(CHILDID_SELF);
                return acc_location(&acc, &own).filter(|rect| rect.contains(point.x, point.y));
            }
        };
        let vt = unsafe { hit.Anonymous.Anonymous.vt };
        if vt == VT_DISPATCH {
            let dispatch = unsafe { hit.Anonymous.Anonymous.Anonymous.pdispVal.clone() };
            let dispatch = (*dispatch).clone()?;
            let child = dispatch.cast::<IAccessible>().ok()?;
            let _ = unsafe { VariantClear(&mut hit) };
            acc = child;
            element.hit_acc = Some(acc.clone());
            continue;
        }
        if vt == VT_I4 {
            let child_id = unsafe { hit.Anonymous.Anonymous.Anonymous.lVal };
            let _ = unsafe { VariantClear(&mut hit) };
            if child_id == CHILDID_SELF {
                // The deepest dispatched node is the element under the cursor,
                // but its rectangle can still be a large container: walk its
                // children for the smallest accessible node at the point.
                if let Some(deep) = msaa_deepest(&acc, point, node_limit) {
                    element.hit_acc = Some(acc.clone());
                    return Some(deep);
                }
                let own = child_variant(CHILDID_SELF);
                let rect = acc_location(&acc, &own)?;
                element.hit_acc = Some(acc.clone());
                return rect.contains(point.x, point.y).then_some(rect);
            }
            let child = child_variant(child_id);
            let rect = acc_location(&acc, &child)?;
            element.hit_acc = Some(acc.clone());
            if rect.contains(point.x, point.y) {
                return Some(rect);
            }
            // The child rectangle overflowed: step back to its parent.
            let self_variant = child_variant(CHILDID_SELF);
            if let Ok(parent) = unsafe { acc.accParent() }
                && let Ok(parent) = parent.cast::<IAccessible>()
                && let Some(rect) = acc_location(&parent, &self_variant)
                && rect.contains(point.x, point.y)
            {
                return Some(rect);
            }
            return Some(rect);
        }

        let _ = unsafe { VariantClear(&mut hit) };
        return None;
    }
    None
}
/// Walk the MSAA subtree for the smallest node whose rectangle contains the
/// point. Bounded so a huge browser document cannot stall the detector.
fn msaa_deepest(acc: &IAccessible, point: PointI, node_limit: usize) -> Option<RectI> {
    const MAX_CHILDREN: usize = 32;
    let mut best: Option<RectI> = None;
    let mut stack = vec![acc.clone()];
    let mut visited = 0usize;
    let self_variant = child_variant(CHILDID_SELF);
    while let Some(node) = stack.pop() {
        if visited >= node_limit {
            break;
        }
        visited += 1;
        let count =
            unsafe { node.accChildCount().unwrap_or(0) }.clamp(0, MAX_CHILDREN as i32) as usize;
        if count == 0 {
            continue;
        }
        let mut children = vec![VARIANT::default(); count];
        let mut obtained = 0i32;
        if unsafe { AccessibleChildren(&node, 0, &mut children, &mut obtained) }.is_err() {
            continue;
        }
        for child in children.iter_mut().take(obtained.max(0) as usize) {
            let state = unsafe { node.get_accState(child) }.ok();
            let hidden = state
                .as_ref()
                .and_then(variant_i32)
                .is_some_and(|state| state & MSAA_HIDDEN_STATE != 0);
            if !hidden {
                if unsafe { child.Anonymous.Anonymous.vt } == VT_DISPATCH {
                    let dispatch = unsafe { child.Anonymous.Anonymous.Anonymous.pdispVal.clone() };
                    if let Some(dispatch) = (*dispatch).clone()
                        && let Ok(next) = dispatch.cast::<IAccessible>()
                        && let Some(rect) = acc_location(&next, &self_variant)
                        && rect.contains(point.x, point.y)
                        && best.is_none_or(|known| area(rect) < area(known))
                    {
                        best = Some(rect);
                        stack.push(next);
                    }
                }
                if let Some(rect) = acc_location(&node, child)
                    && rect.contains(point.x, point.y)
                    && best.is_none_or(|known| area(rect) < area(known))
                {
                    best = Some(rect);
                }
            }
            if let Some(mut state) = state {
                let _ = unsafe { VariantClear(&mut state) };
            }
        }
        unsafe { ClearVariantArray(&mut children) };
    }
    best
}

/// Parent step: MSAA `accParent`, skipping ancestors with the same rectangle
/// so one wheel tick always changes the visible highlight.
fn msaa_parent(element: &mut WinElement, current: RectI) -> Option<RectI> {
    let self_variant = child_variant(CHILDID_SELF);
    let mut acc = element
        .hit_acc
        .clone()
        .or_else(|| element.acc.clone())
        .or_else(|| accessible_from(hwnd_from(element.hwnd), OBJID_WINDOW))?;
    for _ in 0..8 {
        let parent = unsafe { acc.accParent() }
            .ok()?
            .cast::<IAccessible>()
            .ok()?;
        let rect = acc_location(&parent, &self_variant)?;
        if rect != current {
            element.hit_acc = Some(parent);
            return Some(rect);
        }
        acc = parent;
    }
    None
}

/// One wheel-down step: the smallest MSAA child containing the point.
fn msaa_child(element: &mut WinElement, point: PointI, current: RectI) -> Option<RectI> {
    let acc = element
        .hit_acc
        .clone()
        .or_else(|| element.acc.clone())
        .or_else(|| accessible_from(hwnd_from(element.hwnd), OBJID_WINDOW))?;
    let count = unsafe { acc.accChildCount().ok()? }.clamp(0, 64) as usize;
    if count == 0 {
        return None;
    }
    let mut children = vec![VARIANT::default(); count];
    let mut obtained = 0i32;
    if unsafe { AccessibleChildren(&acc, 0, &mut children, &mut obtained) }.is_err() {
        return None;
    }
    let mut best: Option<(RectI, IAccessible)> = None;
    for child in children.iter_mut().take(obtained.max(0) as usize) {
        if unsafe { child.Anonymous.Anonymous.vt } == VT_DISPATCH {
            let dispatch = unsafe { child.Anonymous.Anonymous.Anonymous.pdispVal.clone() };
            let Some(dispatch) = (*dispatch).clone() else {
                continue;
            };
            let Ok(next) = dispatch.cast::<IAccessible>() else {
                continue;
            };
            let own = child_variant(CHILDID_SELF);
            if let Some(rect) = acc_location(&next, &own)
                && rect.contains(point.x, point.y)
                && area(rect) < area(current)
                && best
                    .as_ref()
                    .is_none_or(|(known, _)| area(rect) < area(*known))
            {
                best = Some((rect, next));
            }
        }
    }
    unsafe { ClearVariantArray(&mut children) };
    let (rect, node) = best?;
    element.hit_acc = Some(node);
    Some(rect)
}

fn child_hit(hwnd: HWND, point: PointI) -> Option<RectI> {
    let mut local = POINT {
        x: point.x,
        y: point.y,
    };
    unsafe {
        if !ScreenToClient(hwnd, &mut local).as_bool() {
            return None;
        }
        let child = ChildWindowFromPoint(hwnd, local);
        if child.0.is_null() || child.0 == hwnd.0 {
            return None;
        }
        let rect = window_rect(child).intersect(&window_rect(hwnd));
        (!rect.is_empty()).then_some(rect)
    }
}

/// Descend through nested child windows until the point no longer hits one.
fn child_hit_deep(hwnd: HWND, point: PointI) -> Option<RectI> {
    let root = window_rect(hwnd);
    let mut current = hwnd;
    let mut best = None;
    for _ in 0..8 {
        let mut local = POINT {
            x: point.x,
            y: point.y,
        };
        if !unsafe { ScreenToClient(current, &mut local) }.as_bool() {
            break;
        }
        let child = unsafe { ChildWindowFromPoint(current, local) };
        if child.0.is_null() || child.0 == current.0 {
            break;
        }
        best = Some(window_rect(child).intersect(&root));
        current = child;
    }
    best
}

fn menu_hit(element: &WinElement, point: PointI) -> Option<RectI> {
    element.menu_rects.hit(point, element.rect)
}

fn menu_parent(element: &WinElement, current: RectI) -> Option<RectI> {
    element.menu_rects.parent(current)
}

/// Recursively collect menu-item rectangles (max 512 nodes).
fn menu_rectangles(hwnd: HWND, window: RectI, node_limit: usize) -> Vec<RectI> {
    let mut rects = vec![window]; // index 0 always covers the cursor
    let Some(root) = accessible_from(hwnd, OBJID_CLIENT) else {
        return rects;
    };
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(acc) = stack.pop() {
        if visited >= node_limit {
            break;
        }
        visited += 1;
        let count = unsafe { acc.accChildCount().unwrap_or(0) }.clamp(0, 64) as usize;
        if count == 0 {
            continue;
        }
        let mut children = vec![VARIANT::default(); count];
        let mut obtained = 0i32;
        if unsafe { AccessibleChildren(&acc, 0, &mut children, &mut obtained) }.is_err() {
            continue;
        }
        for child in children.iter_mut().take(obtained.max(0) as usize) {
            if unsafe { child.Anonymous.Anonymous.vt } == VT_DISPATCH {
                let dispatch = unsafe { child.Anonymous.Anonymous.Anonymous.pdispVal.clone() };
                if let Some(dispatch) = (*dispatch).clone()
                    && let Ok(next) = dispatch.cast::<IAccessible>()
                {
                    stack.push(next);
                }
            }
            let state = unsafe { acc.get_accState(child) }.ok();
            let role = unsafe { acc.get_accRole(child) }.ok();
            let hidden = state.as_ref().and_then(variant_i32).unwrap_or(0) & MSAA_HIDDEN_STATE != 0;
            let wanted = role.as_ref().and_then(variant_i32).is_some_and(|role| {
                role as u32 == ROLE_SYSTEM_MENUPOPUP || role as u32 == ROLE_SYSTEM_MENUITEM
            });
            if !hidden
                && wanted
                && let Some(rect) = acc_location(&acc, child)
            {
                let rect = rect.intersect(&window);
                if !rect.is_empty() && !rects.contains(&rect) {
                    rects.push(rect);
                }
            }
            if let Some(mut state) = state {
                let _ = unsafe { VariantClear(&mut state) };
            }
            if let Some(mut role) = role {
                let _ = unsafe { VariantClear(&mut role) };
            }
        }
        unsafe { ClearVariantArray(&mut children) };
    }
    rects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coarse_window_sized_hits_are_rejected() {
        let base = RectI::new(100, 100, 1006, 663);
        assert!(is_whole_window(RectI::new(103, 104, 993, 656), base));
        assert!(!is_whole_window(RectI::new(120, 130, 200, 80), base));
    }
}
