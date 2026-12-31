//! Window/UI element detection on macOS.
//!
//! A session snapshot of on-screen windows comes from CoreGraphics'
//! `CGWindowListCopyWindowInfo` (front-to-back order). Each window's owner pid
//! gets an `AXUIElement` application root; hit testing descends the
//! accessibility tree bounded by `DetectionPolicy`, picking the deepest node
//! whose frame contains the point. Wheel up/down steps through ancestors and
//! children. All AX calls run on one worker thread via the shared host.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use iris_core::geometry::RectI;
use iris_element::{
    DetectionPolicy, DetectorConfig, DetectorEngine, DetectorHost, ElementDetection, ElementKind,
    ElementQuery, PointCache, PointI, UiElement, UiElementDetector,
};
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType, ConcreteType,
};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGWindowAlpha, kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};

const AX_CHILDREN: &str = "AXChildren";
const AX_POSITION: &str = "AXPosition";
const AX_SIZE: &str = "AXSize";
const AX_PARENT: &str = "AXParent";

/// Ask for Accessibility access once per process when element detection runs
/// without the permission; macOS only lists the app in System Settings after
/// the prompt is requested.
fn prompt_accessibility_once() {
    static PROMPTED: AtomicBool = AtomicBool::new(false);
    if PROMPTED.swap(true, Ordering::Relaxed) {
        return;
    }
    if !unsafe { objc2_application_services::AXIsProcessTrusted() } {
        crate::diagnostics::request_accessibility_permission();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refiner {
    Ax,
}

impl Refiner {
    fn kind(self) -> ElementKind {
        match self {
            Self::Ax => ElementKind::Accessible,
        }
    }
}

struct MacElement {
    window_id: u32,
    rect: RectI,
    pid: i32,
    refiner: Refiner,
    process: String,
    title: String,
    hit_element: Option<CFRetained<AXUIElement>>,
}

pub struct MacUiDetector {
    host: DetectorHost<MacEngine>,
}

impl MacUiDetector {
    pub fn new() -> Self {
        Self {
            host: DetectorHost::with_factory(MacEngine::default),
        }
    }
}

impl Default for MacUiDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl UiElementDetector for MacUiDetector {
    fn configure(&self, config: DetectorConfig) {
        self.host.configure(config);
    }

    fn request(&self, query: ElementQuery) {
        prompt_accessibility_once();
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
struct MacEngine {
    elements: Vec<MacElement>,
    monitors: Vec<(RectI, f32)>,
    policy: DetectionPolicy,
}

impl DetectorEngine for MacEngine {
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
        self.detect_impl(query, cache, config.only_window)
    }

    fn reset_cache(&mut self) {
        for element in &mut self.elements {
            element.hit_element = None;
        }
    }
}

impl MacEngine {
    fn rebuild_impl(&mut self, config: &DetectorConfig, policy: &DetectionPolicy) {
        let started = Instant::now();
        self.elements.clear();
        self.policy = policy.clone();
        self.monitors = crate::display::display_scales();

        let list = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            0,
        );
        let Some(list) = list else {
            log::warn!("CGWindowListCopyWindowInfo returned no windows");
            return;
        };
        let count = list.count();
        for i in 0..count {
            let raw = unsafe { list.value_at_index(i) };
            let Some(info) = (unsafe { cf_value::<CFDictionary>(raw) }) else {
                continue;
            };
            let number = unsafe { cf_number(&info, kCGWindowNumber) };
            let pid = unsafe { cf_number(&info, kCGWindowOwnerPID) };
            let (Some(window_id), Some(pid)) = (number, pid) else {
                continue;
            };
            let layer = unsafe { cf_number(&info, kCGWindowLayer) }.unwrap_or(0);
            let alpha = unsafe { cf_float(&info, kCGWindowAlpha) }.unwrap_or(1.0);
            let on_screen = unsafe { cf_bool(&info, kCGWindowIsOnscreen) }.unwrap_or(false);
            if window_id == 0 || pid == 0 || layer > 0 || alpha <= 0.0 || !on_screen {
                continue;
            }
            if config.excluded.contains(&(window_id as isize)) {
                continue;
            }
            let process = unsafe { cf_string(&info, kCGWindowOwnerName) }.unwrap_or_default();
            if process.eq_ignore_ascii_case("IrisPick") {
                continue;
            }
            let title = unsafe { cf_string(&info, kCGWindowName) }.unwrap_or_default();
            let Some(bounds) =
                (unsafe { cf_value::<CFDictionary>(cf_raw(&info, kCGWindowBounds)) })
            else {
                continue;
            };
            let mut cg = objc2_core_foundation::CGRect::default();
            if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &mut cg) } {
                continue;
            }
            let center = PointI {
                x: cg.origin.x.round() as i32 + (cg.size.width.round() as i32) / 2,
                y: cg.origin.y.round() as i32 + (cg.size.height.round() as i32) / 2,
            };
            let scale = scale_for_point(center, &self.monitors);
            let rect = scale_rect(
                RectI::new(
                    cg.origin.x.round() as i32,
                    cg.origin.y.round() as i32,
                    cg.size.width.round() as i32,
                    cg.size.height.round() as i32,
                ),
                scale,
            );
            if rect.is_empty() {
                continue;
            }
            self.elements.push(MacElement {
                window_id: window_id as u32,
                rect,
                pid,
                refiner: Refiner::Ax,
                process,
                title,
                hit_element: None,
            });
        }
        log::debug!(
            "ui detector snapshot: {} windows in {} ms",
            self.elements.len(),
            started.elapsed().as_millis()
        );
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
        let cached = cache.as_ref().and_then(|(id, rect)| {
            (*id == self.elements[index].window_id as isize).then_some(*rect)
        });
        let base = self.elements[index].rect;
        let mut rect = if only_window {
            base
        } else {
            cached.unwrap_or(base)
        };
        let mut kind = if !only_window && cached.is_some() {
            self.elements[index].refiner.kind()
        } else {
            ElementKind::Window
        };
        if !only_window {
            // A Hit follows every mouse move. If the user has navigated with
            // the wheel (parent/child), the cache holds their chosen level;
            // re-descending here would snap back to the deepest element. Reuse
            // the cached rect while the pointer stays inside it.
            let reuse = matches!(query, ElementQuery::Hit(_))
                && cached.is_some_and(|cached_rect| cached_rect.contains(point.x, point.y));
            let scale = scale_for_point(point, &self.monitors);
            let result = if reuse {
                None
            } else {
                match query {
                    ElementQuery::Hit(_) => self.refine_hit(index, point, base, scale),
                    ElementQuery::Child(_) => self.refine_child(index, point, base, scale),
                    ElementQuery::Parent(_) => self.refine_parent(index, point, base, scale),
                }
            };
            if let Some((found, node)) = result {
                rect = found;
                self.elements[index].hit_element = Some(node);
                kind = self.elements[index].refiner.kind();
                *cache = Some((self.elements[index].window_id as isize, rect));
            }
        }
        let element = &self.elements[index];
        Some(UiElement {
            rect,
            kind,
            process: element.process.clone(),
            class: String::new(),
            title: element.title.clone(),
        })
    }

    fn refine_hit(
        &self,
        index: usize,
        point: PointI,
        base: RectI,
        scale: f32,
    ) -> Option<(RectI, CFRetained<AXUIElement>)> {
        let window = window_element(self.elements[index].pid)?;
        ax_deepest(&window, point, base, scale, &self.policy)
    }

    fn refine_child(
        &self,
        index: usize,
        point: PointI,
        base: RectI,
        scale: f32,
    ) -> Option<(RectI, CFRetained<AXUIElement>)> {
        let current = self.elements[index].hit_element.clone()?;
        let children = ax_attribute_array(&current, AX_CHILDREN)?;
        let mut best: Option<(RectI, CFRetained<AXUIElement>)> = None;
        for child in children {
            if let Some(mut rect) = ax_rect(&child, scale) {
                rect = rect.intersect(&base);
                if rect.contains(point.x, point.y)
                    && !rect.is_empty()
                    && best
                        .as_ref()
                        .is_none_or(|(known, _)| rect.area() < known.area())
                {
                    best = Some((rect, child));
                }
            }
        }
        best
    }

    fn refine_parent(
        &self,
        index: usize,
        point: PointI,
        base: RectI,
        scale: f32,
    ) -> Option<(RectI, CFRetained<AXUIElement>)> {
        let current = self.elements[index].hit_element.clone()?;
        let parent = ax_attribute_element(&current, AX_PARENT)
            .or_else(|| window_element(self.elements[index].pid))?;
        let rect = ax_rect(&parent, scale)?.intersect(&base);
        (rect.contains(point.x, point.y) && !rect.is_empty()).then_some((rect, parent))
    }
}

fn ax_deepest(
    root: &CFRetained<AXUIElement>,
    point: PointI,
    base: RectI,
    scale: f32,
    policy: &DetectionPolicy,
) -> Option<(RectI, CFRetained<AXUIElement>)> {
    let mut best: Option<(RectI, CFRetained<AXUIElement>)> = None;
    let mut stack = vec![root.clone()];
    let mut visited = 0usize;
    let deadline = Instant::now() + policy.time_limit;
    while let Some(node) = stack.pop() {
        if visited >= policy.node_limit || Instant::now() >= deadline {
            break;
        }
        visited += 1;
        let Some(children) = ax_attribute_array(&node, AX_CHILDREN) else {
            continue;
        };
        for child in children {
            let Some(mut rect) = ax_rect(&child, scale) else {
                continue;
            };
            rect = rect.intersect(&base);
            if !rect.contains(point.x, point.y) || rect.is_empty() {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|(known, _)| rect.area() < known.area())
            {
                best = Some((rect, child.clone()));
            }
            stack.push(child);
        }
    }
    best
}

fn ax_rect(element: &AXUIElement, scale: f32) -> Option<RectI> {
    let position = ax_attribute_value(element, AX_POSITION)?
        .downcast::<AXValue>()
        .ok()?;
    let size = ax_attribute_value(element, AX_SIZE)?
        .downcast::<AXValue>()
        .ok()?;
    let mut origin = objc2_core_foundation::CGPoint::default();
    let mut dimensions = objc2_core_foundation::CGSize::default();
    let ok = unsafe {
        position.value(
            AXValueType::CGPoint,
            NonNull::new(&mut origin as *mut _ as *mut c_void).unwrap(),
        ) && size.value(
            AXValueType::CGSize,
            NonNull::new(&mut dimensions as *mut _ as *mut c_void).unwrap(),
        )
    };
    if !ok || dimensions.width <= 0.0 || dimensions.height <= 0.0 {
        return None;
    }
    Some(scale_rect(
        RectI::new(
            origin.x.round() as i32,
            origin.y.round() as i32,
            dimensions.width.round() as i32,
            dimensions.height.round() as i32,
        ),
        scale,
    ))
}

fn ax_attribute_value(element: &AXUIElement, attribute: &str) -> Option<CFRetained<CFType>> {
    let name = CFString::from_str(attribute);
    let mut value: *const CFType = std::ptr::null();
    let status = unsafe { element.copy_attribute_value(&name, NonNull::new(&mut value).unwrap()) };
    if status != AXError::Success || value.is_null() {
        return None;
    }
    Some(unsafe { CFRetained::from_raw(NonNull::new(value as *mut CFType).unwrap()) })
}

fn ax_attribute_element(element: &AXUIElement, attribute: &str) -> Option<CFRetained<AXUIElement>> {
    ax_attribute_value(element, attribute)?
        .downcast::<AXUIElement>()
        .ok()
}

fn ax_attribute_array(
    element: &AXUIElement,
    attribute: &str,
) -> Option<Vec<CFRetained<AXUIElement>>> {
    let array = ax_attribute_value(element, attribute)?
        .downcast::<CFArray>()
        .ok()?;
    let mut children = Vec::new();
    for i in 0..array.count() {
        let raw = unsafe { array.value_at_index(i) };
        if let Some(child) = unsafe { cf_value::<AXUIElement>(raw) } {
            children.push(child);
        }
    }
    Some(children)
}

fn window_element(pid: i32) -> Option<CFRetained<AXUIElement>> {
    Some(unsafe { AXUIElement::new_application(pid) })
}

/// Retain a CoreFoundation value from a raw, non-null +0 pointer after
/// verifying its concrete type.
unsafe fn cf_value<T: ConcreteType>(raw: *const c_void) -> Option<CFRetained<T>> {
    if raw.is_null() {
        return None;
    }
    let value = unsafe { &*(raw as *const CFType) };
    value.downcast_ref::<T>()?;
    Some(unsafe { CFRetained::retain(NonNull::new(raw as *mut T).unwrap()) })
}

fn cf_raw(info: &CFDictionary, key: &CFString) -> *const c_void {
    let mut value: *const c_void = std::ptr::null();
    let found =
        unsafe { info.value_if_present(key as *const CFString as *const c_void, &mut value) };
    if found { value } else { std::ptr::null() }
}

unsafe fn cf_number(info: &CFDictionary, key: &CFString) -> Option<i32> {
    unsafe { cf_value::<objc2_core_foundation::CFNumber>(cf_raw(info, key)) }
        .and_then(|number| number.as_i32())
}

unsafe fn cf_float(info: &CFDictionary, key: &CFString) -> Option<f32> {
    unsafe { cf_value::<objc2_core_foundation::CFNumber>(cf_raw(info, key)) }
        .and_then(|number| number.as_f32())
}
unsafe fn cf_bool(info: &CFDictionary, key: &CFString) -> Option<bool> {
    unsafe { cf_value::<CFBoolean>(cf_raw(info, key)) }.map(|flag| flag.as_bool())
}

unsafe fn cf_string(info: &CFDictionary, key: &CFString) -> Option<String> {
    unsafe { cf_value::<CFString>(cf_raw(info, key)) }.map(|text| text.to_string())
}

fn scale_rect(rect: RectI, scale: f32) -> RectI {
    if !scale.is_finite() || scale <= 0.0 {
        return rect;
    }
    RectI::new(
        (rect.x as f32 * scale).round() as i32,
        (rect.y as f32 * scale).round() as i32,
        (rect.w as f32 * scale).round() as i32,
        (rect.h as f32 * scale).round() as i32,
    )
}

fn scale_for_point(point: PointI, monitors: &[(RectI, f32)]) -> f32 {
    monitors
        .iter()
        .filter(|(bounds, _)| bounds.contains(point.x, point.y))
        .map(|(_, scale)| *scale)
        .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
        .unwrap_or(2.0)
}
