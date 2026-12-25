//! Geometry primitives shared by overlay, annotations and export.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn intersect(&self, other: &Self) -> Self {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        Self::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }

    /// Area in physical pixels, saturating to zero for empty rectangles.
    pub fn area(&self) -> i64 {
        i64::from(self.w.max(0)) * i64::from(self.h.max(0))
    }

    /// True when `inner` lies entirely inside `self` (both are half-open).
    pub fn contains_rect(&self, inner: Self) -> bool {
        !inner.is_empty()
            && inner.x >= self.x
            && inner.y >= self.y
            && inner.right() <= self.right()
            && inner.bottom() <= self.bottom()
    }

    pub fn width_u32(&self) -> u32 {
        self.w.max(0) as u32
    }

    pub fn height_u32(&self) -> u32 {
        self.h.max(0) as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Round outward to whole physical pixels.
    pub fn to_rect_i(&self) -> RectI {
        let x = self.x.floor() as i32;
        let y = self.y.floor() as i32;
        let r = self.right().ceil() as i32;
        let b = self.bottom().ceil() as i32;
        RectI::new(x, y, r - x, b - y)
    }
}

/// One of the four draggable edges of a selection rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RectEdge {
    Top,
    Right,
    Bottom,
    Left,
}

impl RectF {
    /// Half-open containment, matching [`RectI::contains`].
    pub fn contains_point(&self, p: PointF) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    /// Smallest rectangle containing both `self` and the point `p`.
    ///
    /// Used by click-outside expansion: the clicked point extends only the
    /// edges it lies beyond, so the opposite corner stays anchored.
    pub fn united_point(&self, p: PointF) -> Self {
        let x = self.x.min(p.x);
        let y = self.y.min(p.y);
        Self::new(x, y, self.right().max(p.x) - x, self.bottom().max(p.y) - y)
    }

    /// Move one edge to `coord`, keeping the opposite edge fixed.
    ///
    /// `bounds` is the image size `(w, h)` in the same units; `min_size`
    /// prevents the rectangle from inverting.
    pub fn with_edge(&self, edge: RectEdge, coord: f32, bounds: (f32, f32), min_size: f32) -> Self {
        let min_size = min_size.max(1.0);
        match edge {
            RectEdge::Left => {
                let right = self.right();
                let x = coord.clamp(0.0, (right - min_size).max(0.0));
                Self::new(x, self.y, right - x, self.h)
            }
            RectEdge::Right => {
                let x1 = coord.clamp((self.x + min_size).min(bounds.0), bounds.0);
                Self::new(self.x, self.y, x1 - self.x, self.h)
            }
            RectEdge::Top => {
                let bottom = self.bottom();
                let y = coord.clamp(0.0, (bottom - min_size).max(0.0));
                Self::new(self.x, y, self.w, bottom - y)
            }
            RectEdge::Bottom => {
                let y1 = coord.clamp((self.y + min_size).min(bounds.1), bounds.1);
                Self::new(self.x, self.y, self.w, y1 - self.y)
            }
        }
    }

    /// Grow (positive `delta`) or shrink (negative `delta`) every edge by the
    /// same amount, clamped to `bounds`.
    ///
    /// Returns `None` when the rectangle would collapse below `min_size` on
    /// either axis, so the caller can keep the previous selection untouched.
    pub fn expanded_by(&self, delta: f32, bounds: (f32, f32), min_size: f32) -> Option<Self> {
        let x = (self.x - delta).max(0.0);
        let y = (self.y - delta).max(0.0);
        let x1 = (self.right() + delta).min(bounds.0);
        let y1 = (self.bottom() + delta).min(bounds.1);
        let rect = Self::new(x, y, x1 - x, y1 - y);
        (rect.w >= min_size && rect.h >= min_size).then_some(rect)
    }

    /// Translate by `(dx, dy)` without leaving `bounds`; size is unchanged.
    pub fn moved_by(&self, dx: f32, dy: f32, bounds: (f32, f32)) -> Self {
        Self::new(
            (self.x + dx).clamp(0.0, (bounds.0 - self.w).max(0.0)),
            (self.y + dy).clamp(0.0, (bounds.1 - self.h).max(0.0)),
            self.w,
            self.h,
        )
    }

    /// Resize after an outside press expanded `self` to `press`.
    ///
    /// `self` is the selection before the press. The edges that `press` extended
    /// follow `cursor` (outward grows, inward shrinks); their original opposite
    /// edges stay fixed. Axes the press did not leave stay untouched.
    pub fn resized_from_press(&self, press: PointF, cursor: PointF) -> Self {
        let (x0, x1) = if press.x > self.right() {
            (self.x.min(cursor.x), self.x.max(cursor.x))
        } else if press.x < self.x {
            (self.right().min(cursor.x), self.right().max(cursor.x))
        } else {
            (self.x, self.right())
        };
        let (y0, y1) = if press.y > self.bottom() {
            (self.y.min(cursor.y), self.y.max(cursor.y))
        } else if press.y < self.y {
            (self.bottom().min(cursor.y), self.bottom().max(cursor.y))
        } else {
            (self.y, self.bottom())
        };
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersect_and_rounding() {
        let a = RectI::new(0, 0, 10, 10);
        let b = RectI::new(5, 5, 10, 10);
        assert_eq!(a.intersect(&b), RectI::new(5, 5, 5, 5));
        assert_eq!(
            a.intersect(&RectI::new(20, 20, 1, 1)),
            RectI::new(20, 20, 0, 0)
        );

        let r = RectF::new(1.2, 2.7, 3.1, 4.2);
        assert_eq!(r.to_rect_i(), RectI::new(1, 2, 4, 5));
    }

    #[test]
    fn point_containment_and_union() {
        let rect = RectF::new(10.0, 20.0, 100.0, 50.0);
        assert!(rect.contains_point(PointF { x: 10.0, y: 20.0 }));
        assert!(!rect.contains_point(PointF { x: 110.0, y: 20.0 }));
        assert!(!rect.contains_point(PointF { x: 10.0, y: 70.0 }));

        // Diagonal click: opposite corner stays anchored.
        assert_eq!(
            rect.united_point(PointF { x: 200.0, y: 5.0 }),
            RectF::new(10.0, 5.0, 190.0, 65.0)
        );
        // Edge-only click: only that axis grows.
        assert_eq!(
            rect.united_point(PointF { x: 300.0, y: 40.0 }),
            RectF::new(10.0, 20.0, 290.0, 50.0)
        );
        // Interior click: no change.
        assert_eq!(rect.united_point(PointF { x: 50.0, y: 40.0 }), rect);
    }

    #[test]
    fn edge_drag_keeps_opposite_edge() {
        let rect = RectF::new(30.0, 40.0, 100.0, 60.0);
        let bounds = (1920.0, 1080.0);
        assert_eq!(
            rect.with_edge(RectEdge::Left, 10.0, bounds, 2.0),
            RectF::new(10.0, 40.0, 120.0, 60.0)
        );
        assert_eq!(
            rect.with_edge(RectEdge::Right, 200.0, bounds, 2.0),
            RectF::new(30.0, 40.0, 170.0, 60.0)
        );
        assert_eq!(
            rect.with_edge(RectEdge::Top, 15.0, bounds, 2.0),
            RectF::new(30.0, 15.0, 100.0, 85.0)
        );
        assert_eq!(
            rect.with_edge(RectEdge::Bottom, 70.0, bounds, 2.0),
            RectF::new(30.0, 40.0, 100.0, 30.0)
        );
        // Cannot invert: the moving edge stops min_size short of the opposite.
        assert_eq!(
            rect.with_edge(RectEdge::Left, 500.0, bounds, 2.0),
            RectF::new(128.0, 40.0, 2.0, 60.0)
        );
        // Clamped to the image on the far side.
        assert_eq!(
            rect.with_edge(RectEdge::Right, 5000.0, bounds, 2.0),
            RectF::new(30.0, 40.0, 1890.0, 60.0)
        );
    }

    #[test]
    fn wheel_step_expands_and_contracts_by_one_pixel() {
        let rect = RectF::new(30.0, 40.0, 100.0, 60.0);
        let bounds = (1920.0, 1080.0);
        assert_eq!(
            rect.expanded_by(1.0, bounds, 2.0),
            Some(RectF::new(29.0, 39.0, 102.0, 62.0))
        );
        assert_eq!(
            rect.expanded_by(-1.0, bounds, 2.0),
            Some(RectF::new(31.0, 41.0, 98.0, 58.0))
        );
        // At the image edge only the free side grows.
        let corner = RectF::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(
            corner.expanded_by(1.0, bounds, 2.0),
            Some(RectF::new(0.0, 0.0, 101.0, 101.0))
        );
        // Refuse to collapse below min_size.
        let thin = RectF::new(0.0, 0.0, 2.0, 2.0);
        assert_eq!(thin.expanded_by(-1.0, bounds, 2.0), None);
    }

    #[test]
    fn move_keeps_size_and_clamps_to_frame() {
        let rect = RectF::new(30.0, 40.0, 100.0, 60.0);
        let bounds = (1920.0, 1080.0);
        assert_eq!(
            rect.moved_by(15.0, -10.0, bounds),
            RectF::new(45.0, 30.0, 100.0, 60.0)
        );
        assert_eq!(
            rect.moved_by(-100.0, -100.0, bounds),
            RectF::new(0.0, 0.0, 100.0, 60.0)
        );
        assert_eq!(
            rect.moved_by(5000.0, 5000.0, bounds),
            RectF::new(1820.0, 1020.0, 100.0, 60.0)
        );
    }

    #[test]
    fn outside_press_drag_expands_then_shrinks() {
        let rect = RectF::new(100.0, 100.0, 200.0, 200.0);
        let press = PointF { x: 400.0, y: 350.0 };
        // At the press point the result equals the union expansion.
        assert_eq!(
            rect.resized_from_press(press, press),
            rect.united_point(press)
        );
        // Moving further out grows only the grabbed edges.
        assert_eq!(
            rect.resized_from_press(press, PointF { x: 500.0, y: 400.0 }),
            RectF::new(100.0, 100.0, 400.0, 300.0)
        );
        // Moving back shrinks toward the original opposite edges.
        assert_eq!(
            rect.resized_from_press(press, PointF { x: 150.0, y: 150.0 }),
            RectF::new(100.0, 100.0, 50.0, 50.0)
        );
        // Press outside only horizontally: y range stays the original one.
        let right = PointF { x: 400.0, y: 200.0 };
        assert_eq!(
            rect.resized_from_press(right, PointF { x: 350.0, y: 900.0 }),
            RectF::new(100.0, 100.0, 250.0, 200.0)
        );
    }
}
