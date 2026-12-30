//! Wayland positions are logical, while the shared monitor and element APIs use
//! physical pixels. Keep exact compositor rectangles alongside the latest
//! enumeration so fractional scales never have to reconstruct logical origins.

use std::sync::RwLock;

use iris_core::frame::MonitorInfo;
use iris_core::geometry::{RectF, RectI};

static OUTPUTS: RwLock<Vec<(MonitorInfo, RectI)>> = RwLock::new(Vec::new());

/// A logical edge must map to the same position for every output. Integrate
/// the largest pixel density over each interval so two non-overlapping outputs
/// stay disjoint, including when the denser output is left of or above another.
fn axis_origins(spans: &[(i32, i32, i32)]) -> Vec<i32> {
    let mut edges = vec![0];
    for &(start, length, _) in spans {
        edges.extend([start, start + length]);
    }
    edges.sort_unstable();
    edges.dedup();
    let mut offsets = vec![0.0];
    for pair in edges.windows(2) {
        let density = spans
            .iter()
            .filter(|&&(start, length, _)| start <= pair[0] && pair[0] < start + length)
            .map(|&(_, length, pixels)| f64::from(pixels) / f64::from(length))
            .reduce(f64::max)
            .unwrap_or(1.0);
        offsets.push(offsets.last().unwrap() + f64::from(pair[1] - pair[0]) * density);
    }
    let origin = offsets[edges.binary_search(&0).unwrap()];
    spans
        .iter()
        .map(|&(start, _, _)| {
            (offsets[edges.binary_search(&start).unwrap()] - origin).round() as i32
        })
        .collect()
}

pub(super) fn publish(mut outputs: Vec<(MonitorInfo, RectI)>) -> Vec<MonitorInfo> {
    let horizontal: Vec<_> = outputs
        .iter()
        .map(|(m, l)| (l.x, l.w, m.bounds_phys.w))
        .collect();
    let vertical: Vec<_> = outputs
        .iter()
        .map(|(m, l)| (l.y, l.h, m.bounds_phys.h))
        .collect();
    let xs = axis_origins(&horizontal);
    let ys = axis_origins(&vertical);
    for (i, (monitor, _)) in outputs.iter_mut().enumerate() {
        monitor.bounds_phys.x = xs[i];
        monitor.bounds_phys.y = ys[i];
        monitor.work_phys = monitor.bounds_phys;
    }
    let monitors = outputs.iter().map(|(m, _)| m.clone()).collect();
    *OUTPUTS.write().unwrap_or_else(|e| e.into_inner()) = outputs;
    monitors
}

pub(crate) fn logical_bounds(monitor: &MonitorInfo) -> RectI {
    let outputs = OUTPUTS.read().unwrap_or_else(|e| e.into_inner());
    // HDR luminance can change independently of the output layout.
    if let Some((_, rect)) = outputs.iter().find(|(entry, _)| {
        entry.device_name == monitor.device_name
            && entry.bounds_phys == monitor.bounds_phys
            && entry.scale == monitor.scale
    }) {
        return *rect;
    }
    // Standalone monitor descriptions lack xdg-output metadata.
    let b = monitor.bounds_phys;
    let logical = |v: i32| (v as f32 / monitor.scale.max(0.5)).round() as i32;
    RectI::new(logical(b.x), logical(b.y), logical(b.w), logical(b.h))
}

/// Project through a known output. A pin's origin can lie outside that
/// output even when its center is on it.
pub(crate) fn project_point(from: RectI, to: RectI, x: f64, y: f64) -> Option<(f64, f64)> {
    if from.is_empty() || to.is_empty() {
        return None;
    }
    Some((
        f64::from(to.x) + (x - f64::from(from.x)) * f64::from(to.w) / f64::from(from.w),
        f64::from(to.y) + (y - f64::from(from.y)) * f64::from(to.h) / f64::from(from.h),
    ))
}

pub(crate) fn logical_to_physical(monitors: &[MonitorInfo], x: f64, y: f64) -> Option<(i32, i32)> {
    monitors.iter().find_map(|monitor| {
        let bounds = monitor.bounds_phys;
        let logical = logical_bounds(monitor);
        if !logical.contains(x.floor() as i32, y.floor() as i32) {
            return None;
        }
        let (px, py) = project_point(logical, bounds, x, y)?;
        Some((
            (px.round() as i32).min(bounds.right() - 1),
            (py.round() as i32).min(bounds.bottom() - 1),
        ))
    })
}

/// Select by window center. Keep the nearest output for a partially
/// offscreen window or an origin just outside the desktop.
pub(crate) fn physical_to_logical(monitors: &[MonitorInfo], rect: RectF) -> Option<RectF> {
    let cx = (rect.x + rect.w * 0.5).floor() as i32;
    let cy = (rect.y + rect.h * 0.5).floor() as i32;
    let monitor = monitors
        .iter()
        .filter(|m| !m.bounds_phys.is_empty())
        .min_by_key(|m| {
            let b = m.bounds_phys;
            let dx = u64::from(cx.abs_diff(cx.clamp(b.x, b.right() - 1)));
            let dy = u64::from(cy.abs_diff(cy.clamp(b.y, b.bottom() - 1)));
            (dx * dx).saturating_add(dy * dy)
        })?;
    let (x, y) = project_point(
        monitor.bounds_phys,
        logical_bounds(monitor),
        rect.x.into(),
        rect.y.into(),
    )?;
    let scale = monitor.scale.max(0.5);
    Some(RectF::new(
        x as f32,
        y as f32,
        rect.w / scale,
        rect.h / scale,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_dpi_origins_and_exclusive_edges() {
        let output = |id, x, w, scale| {
            let bounds = RectI::new(0, 0, w, 1080);
            (
                MonitorInfo {
                    id,
                    device_name: format!("test-{id}"),
                    bounds_phys: bounds,
                    work_phys: bounds,
                    scale,
                    hdr: None,
                    native_handle: -1,
                    adapter_luid: 0,
                },
                RectI::new(x, 0, 1920, (1080.0 / scale) as i32),
            )
        };
        let project = |list: &[MonitorInfo], x, y| {
            physical_to_logical(list, RectF::new(x, y, 0., 0.)).map(|r| (r.x, r.y))
        };
        let list = publish(vec![
            output(0, 0, 3840, 2.0),
            output(1, 1920, 1920, 1.0),
            output(2, -1920, 2880, 1.5),
        ]);
        assert_eq!(list[0].bounds_phys.right(), list[1].bounds_phys.x);
        assert_eq!(list[2].bounds_phys.x, -2880);
        assert_eq!(logical_to_physical(&list, 1920.0, 4.0), Some((3840, 4)));
        assert_eq!(logical_to_physical(&list, 1919.99, 4.0), Some((3839, 8)));
        assert_eq!(logical_to_physical(&list, -0.01, 2.0), Some((-1, 3)));
        assert_eq!(project(&list, -30.0, 15.0), Some((-20.0, 10.0)));
        assert_eq!(project(&list, 3940.0, 15.0), Some((2020.0, 15.0)));
        assert_eq!(logical_to_physical(&list, 3840.0, 0.0), None);
        // The first pin straddles the seam. Its right-hand output starts
        // at physical x=3840 and logical x=1920.
        assert_eq!(
            physical_to_logical(&list, RectF::new(3736., 476., 268., 148.)),
            Some(RectF::new(1816., 476., 268., 148.))
        );
        let mut dimmed = list[1].clone();
        dimmed.hdr = Some(iris_core::frame::HdrDisplayInfo {
            min_nits: 0.005,
            max_nits: 456.,
            max_full_frame_nits: 456.,
            sdr_white_nits: 46.,
            unit_nits: 80.,
            capture_encoding: iris_core::frame::HdrCaptureEncoding::Unspecified,
        });
        assert_eq!(logical_bounds(&dimmed), logical_bounds(&list[1]));

        // The HiDPI output is to the right and 200 logical pixels lower.
        // Its offset comes from the desktop, only local pixels scale by two.
        let mut right = output(1, 1920, 3840, 2.0);
        right.1.y = 200;
        let list = publish(vec![output(0, 0, 1920, 1.0), right]);
        assert_eq!(list[1].bounds_phys, RectI::new(1920, 200, 3840, 1080));
        assert_eq!(logical_bounds(&list[1]), RectI::new(1920, 200, 1920, 540));
        assert_eq!(logical_to_physical(&list, 1920.0, 199.0), None);
        assert_eq!(logical_to_physical(&list, 1930.0, 220.0), Some((1940, 240)));
        assert_eq!(project(&list, 1940.0, 240.0), Some((1930.0, 220.0)));
    }

    #[test]
    fn axis_preserves_gaps_and_order_independent_of_enumeration() {
        assert_eq!(
            axis_origins(&[(110, 40, 40), (-80, 80, 100), (0, 100, 150)]),
            [160, -100, 0]
        );
        assert_eq!(
            axis_origins(&[(0, 100, 100), (0, 100, 200), (100, 50, 50)]),
            [0, 0, 200]
        );
    }
}
