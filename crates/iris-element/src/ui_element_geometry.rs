//! Platform-independent geometry used by element detection backends.
//!
//! Menu/popup rectangles and top-level window filtering are pure data work;
//! only the source of the rectangles and window flags is OS-specific.

use iris_core::geometry::RectI;

use crate::ui_element::{CompatLists, ElementKind, PointI};

/// Rectangle table behind the menu-item refiner.
#[derive(Debug, Clone)]
pub struct RectTable {
    owner: RectI,
    rects: Vec<RectI>,
}

impl RectTable {
    /// The first entry is always the owning window so the cursor has a hit.
    pub fn new(owner: RectI) -> Self {
        Self {
            owner,
            rects: vec![owner],
        }
    }

    /// Add a candidate rectangle, clipped to the owner and de-duplicated.
    pub fn add(&mut self, rect: RectI) -> bool {
        let rect = rect.intersect(&self.owner);
        if rect.is_empty() || self.rects.contains(&rect) {
            return false;
        }
        self.rects.push(rect);
        true
    }

    pub fn len(&self) -> usize {
        self.rects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rects.len() <= 1
    }

    /// Smallest rectangle inside `current` that still contains the point.
    pub fn hit(&self, point: PointI, current: RectI) -> Option<RectI> {
        let mut best = current;
        for rect in &self.rects {
            if current.contains_rect(*rect)
                && rect.contains(point.x, point.y)
                && rect.area() < best.area()
            {
                best = *rect;
            }
        }
        (best.area() < current.area()).then_some(best)
    }

    /// Smallest rectangle containing `current` (one level up).
    pub fn parent(&self, current: RectI) -> Option<RectI> {
        let mut best = self.owner;
        for rect in &self.rects {
            if rect.contains_rect(current)
                && rect.area() < best.area()
                && rect.area() > current.area()
            {
                best = *rect;
            }
        }
        (best.area() < self.owner.area() || best != self.owner).then_some(best)
    }
}

/// OS-independent description of one top-level window.
#[derive(Debug, Clone)]
pub struct WindowCandidate {
    /// Native handle or window id, opaque to shared code.
    pub id: u64,
    pub rect: RectI,
    pub class: String,
    pub process: String,
    pub title: String,
    pub visible: bool,
    pub transparent: bool,
    pub cloaked: bool,
}

impl WindowCandidate {
    /// Window classification: compatibility blacklist first, then browser.
    pub fn kind(&self, lists: &CompatLists) -> ElementKind {
        if lists.is_child_only(&self.process, &self.class) {
            ElementKind::ChildWindow
        } else {
            ElementKind::Accessible
        }
    }

    pub fn is_desktop(&self, lists: &CompatLists) -> bool {
        lists.is_desktop(&self.process, &self.class)
    }
}

/// Apply the compatibility filters in Z order (input order is preserved).
pub fn filter_snapshot(
    candidates: Vec<WindowCandidate>,
    virtual_desktop: RectI,
    excluded: &[isize],
    lists: &CompatLists,
) -> Vec<WindowCandidate> {
    candidates
        .into_iter()
        .filter(|candidate| {
            if !candidate.visible
                || candidate.transparent
                || candidate.cloaked
                || lists.is_ignored(&candidate.class)
            {
                return false;
            }
            let rect = candidate.rect.intersect(&virtual_desktop);
            if rect.is_empty() {
                return false;
            }
            !excluded.iter().any(|hwnd| *hwnd as u64 == candidate.id)
        })
        .map(|mut candidate| {
            candidate.rect = candidate.rect.intersect(&virtual_desktop);
            candidate
        })
        .collect()
}
