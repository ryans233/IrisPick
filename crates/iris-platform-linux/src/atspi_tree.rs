//! AT-SPI2 accessibility-tree refinement for Linux window elements.
//!
//! GNOME/Mutter and most Wayland toolkits report component extents relative to
//! the window rather than the screen. The caller supplies the window's client
//! origin and scale so local logical rectangles can be converted to IrisPick's
//! physical screen coordinates.

use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use atspi::proxy::accessible::AccessibleProxy;
use atspi::proxy::bus::BusProxy;
use atspi::proxy::component::ComponentProxy;
use atspi::{CoordType, ObjectRefOwned, State};
use iris_core::frame::MonitorInfo;
use iris_core::geometry::RectI;
use iris_element::{DetectionPolicy, PointI};
use zbus::names::BusName;
use zbus::proxy::CacheProperties;

use crate::ui_detect::{OutputRect, WindowEntry};

const ATSPI_TIMEOUT: Duration = Duration::from_millis(180);

#[derive(Clone, Debug)]
pub struct AppRef {
    pub name: String,
    pub path: String,
}

#[derive(Clone)]
pub struct AtspiClient {
    conn: zbus::Connection,
}

#[derive(Debug, Clone, Copy)]
struct RawExtents {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl RawExtents {
    fn is_valid(self) -> bool {
        self.w > 0
            && self.h > 0
            && [self.x, self.y, self.w, self.h]
                .into_iter()
                .all(|v| v.unsigned_abs() < (i32::MAX / 16) as u32)
    }

    fn coordinates(self, monitors: &[MonitorInfo]) -> CoordType {
        // X11 uses root coordinates. On Wayland the screen position can be
        // (0, 0) for every control, even with accurate window coordinates.
        if monitors.is_empty() || self.x.abs() > 2 || self.y.abs() > 2 {
            CoordType::Screen
        } else {
            CoordType::Window
        }
    }

    /// Some toolkits include client-drawn shadows in the accessible frame.
    /// Choose the surface only when its dimensions match better than the
    /// visible client, keeping both origins unclipped on spanning windows.
    fn local_bounds(self, client: RectI, buffer: Option<RectI>, scale: f64) -> RectI {
        let width = (f64::from(self.w) * scale).round() as i32;
        let height = (f64::from(self.h) * scale).round() as i32;
        let distance = |rect: RectI| rect.w.abs_diff(width) + rect.h.abs_diff(height);
        buffer
            .filter(|&rect| distance(rect) < distance(client))
            .unwrap_or(client)
    }

    fn project(
        self,
        coordinates: CoordType,
        client: RectI,
        scale: f64,
        output: OutputRect,
    ) -> RectI {
        if coordinates == CoordType::Screen {
            return output.unclipped([self.x.into(), self.y.into(), self.w.into(), self.h.into()]);
        }
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        RectI::new(
            client.x + px(self.x),
            client.y + px(self.y),
            px(self.x + self.w) - px(self.x),
            px(self.y + self.h) - px(self.y),
        )
    }
}

fn block_on_timeout<F, T>(duration: Duration, future: F) -> Option<T>
where
    F: Future<Output = T>,
{
    futures_lite::future::block_on(async {
        let timer = async_io::Timer::after(duration);
        futures_lite::future::or(async { Some(future.await) }, async {
            timer.await;
            None
        })
        .await
    })
}

impl AtspiClient {
    /// Connect to the accessibility bus (starting it if necessary) without changing
    /// the desktop accessibility preference.
    pub fn connect() -> Option<Self> {
        block_on_timeout(ATSPI_TIMEOUT * 2, Self::connect_async()).flatten()
    }

    async fn connect_async() -> Option<Self> {
        let session = zbus::Connection::session().await.ok()?;
        let bus = BusProxy::new(&session).await.ok()?;
        let address = bus.get_address().await.ok()?;
        let parsed = address.parse::<zbus::Address>().ok()?;
        let conn = zbus::connection::Builder::address(parsed)
            .ok()?
            .build()
            .await
            .ok()?;
        Some(Self { conn })
    }

    pub fn list_apps(&self) -> HashMap<u32, Vec<AppRef>> {
        block_on_timeout(ATSPI_TIMEOUT, self.list_apps_async()).unwrap_or_default()
    }

    async fn list_apps_async(&self) -> HashMap<u32, Vec<AppRef>> {
        let mut apps = HashMap::new();
        let Some(registry) = self
            .accessible("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")
            .await
        else {
            return apps;
        };
        let Ok(children) = registry.get_children().await else {
            return apps;
        };
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&self.conn).await else {
            return apps;
        };
        for child in children {
            let Some(name) = child.name() else {
                continue;
            };
            let Ok(bus_name) = BusName::try_from(name.to_string()) else {
                continue;
            };
            let Ok(pid) = dbus.get_connection_unix_process_id(bus_name).await else {
                continue;
            };
            apps.entry(pid).or_default().push(AppRef {
                name: name.to_string(),
                path: child.path().to_string(),
            });
        }
        apps
    }

    pub fn collect_candidates(
        &self,
        app: &AppRef,
        window: &WindowEntry,
        point: PointI,
        monitors: &[MonitorInfo],
        policy: &DetectionPolicy,
    ) -> Option<Vec<RectI>> {
        block_on_timeout(
            policy
                .time_limit
                .min(Duration::from_millis(400))
                .max(ATSPI_TIMEOUT),
            self.collect_candidates_async(app, window, point, monitors, policy),
        )
        .flatten()
    }

    async fn collect_candidates_async(
        &self,
        app: &AppRef,
        window: &WindowEntry,
        point: PointI,
        monitors: &[MonitorInfo],
        policy: &DetectionPolicy,
    ) -> Option<Vec<RectI>> {
        let root = self.accessible(&app.name, &app.path).await?;
        let children = root.get_children().await.ok()?;
        let scale = if window.scale > 0.0 {
            window.scale
        } else {
            1.0
        };
        let output = OutputRect::at_point(monitors, point);
        // Pick the app frame matching this compositor window.
        let mut frame = None;
        let mut best_score = f64::INFINITY;
        for child in children {
            if child.is_null() {
                continue;
            }
            let Some(proxy) = self.object_accessible(&child).await else {
                continue;
            };
            let Some(extents) = self.extents(&proxy, CoordType::Screen).await else {
                continue;
            };
            if !extents.is_valid() {
                continue;
            }
            let coordinates = extents.coordinates(monitors);
            let bounds = if coordinates == CoordType::Screen {
                window.client_rect
            } else {
                extents.local_bounds(window.client_rect, window.buffer_rect, scale)
            };
            let candidate = extents.project(coordinates, bounds, scale, output);
            let size_diff = f64::from(candidate.w.abs_diff(bounds.w))
                + f64::from(candidate.h.abs_diff(bounds.h));
            let score = size_diff
                + if candidate.contains(point.x, point.y) {
                    0.0
                } else {
                    100_000.0
                };
            if score < best_score {
                best_score = score;
                frame = Some((child, coordinates, bounds));
            }
        }
        let (frame_ref, coordinates, bounds) = frame?;
        let frame_proxy = self.object_accessible(&frame_ref).await?;

        let mut candidates = Vec::new();
        let mut stack = vec![(frame_ref, frame_proxy, 0usize)];
        let mut visited = 0usize;
        while let Some((obj_ref, proxy, depth)) = stack.pop() {
            if depth > policy.max_depth || visited >= policy.node_limit {
                break;
            }
            visited += 1;
            let extents = match self.extents(&proxy, coordinates).await {
                Some(extents) => extents,
                _ => continue,
            };
            let valid = extents.is_valid();
            let rect = if valid {
                let rect = extents
                    .project(coordinates, bounds, scale, output)
                    .intersect(&window.rect);
                (!rect.is_empty()).then_some(rect)
            } else {
                None
            };
            if let Some(rect) = rect {
                if rect.contains(point.x, point.y) && self.is_showing(&proxy).await {
                    candidates.push(rect);
                } else {
                    // A valid non-empty parent rectangle that does not contain
                    // the pointer cannot have a visible child under it.
                    continue;
                }
            }
            if depth == policy.max_depth || visited >= policy.node_limit {
                continue;
            }
            let Ok(children) = proxy.get_children().await else {
                continue;
            };
            for child in children.into_iter().rev() {
                if child.is_null() {
                    continue;
                }
                if let Some(child_proxy) = self.object_accessible(&child).await {
                    stack.push((child, child_proxy, depth + 1));
                }
            }
            let _ = obj_ref;
        }
        Some(candidates)
    }

    async fn accessible<'a>(&'a self, name: &str, path: &str) -> Option<AccessibleProxy<'a>> {
        AccessibleProxy::builder(&self.conn)
            .destination(name.to_string())
            .ok()?
            .path(path.to_string())
            .ok()?
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .ok()
    }

    async fn object_accessible(&self, object: &ObjectRefOwned) -> Option<AccessibleProxy<'_>> {
        let name = object.name()?.to_string();
        let path = object.path().to_string();
        self.accessible(&name, &path).await
    }

    async fn is_showing(&self, accessible: &AccessibleProxy<'_>) -> bool {
        let Ok(state) = accessible.get_state().await else {
            return false;
        };
        state.contains(State::Showing)
    }

    async fn extents(
        &self,
        accessible: &AccessibleProxy<'_>,
        coordinates: CoordType,
    ) -> Option<RawExtents> {
        let destination = accessible.inner().destination().clone();
        let path = accessible.inner().path().clone();
        let component = ComponentProxy::builder(&self.conn)
            .destination(destination)
            .ok()?
            .path(path)
            .ok()?
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .ok()?;
        let (x, y, w, h) = match component.get_extents(coordinates).await {
            Ok(bounds) => bounds,
            Err(_) if coordinates == CoordType::Window => {
                component.get_extents(CoordType::Screen).await.ok()?
            }
            Err(_) => return None,
        };
        Some(RawExtents { x, y, w, h })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_coordinates_follow_the_accessible_frame_at_fractional_scale() {
        let point = PointI { x: 825, y: 527 };
        let output = OutputRect::at_point(&[], point);
        let frame = RawExtents {
            x: 0,
            y: 0,
            w: 532,
            h: 399,
        };
        let client = RectI::new(600, 339, 720, 520);
        let buffer = RectI::new(561, 304, 798, 599);
        let bounds = frame.local_bounds(client, Some(buffer), 1.5);
        assert_eq!(bounds, buffer);
        assert_eq!(frame.local_bounds(client, None, 1.5), client);
        let button = RawExtents {
            x: 96,
            y: 124,
            w: 160,
            h: 50,
        };
        assert_eq!(
            button.project(CoordType::Window, bounds, 1.5, output),
            RectI::new(705, 490, 240, 75)
        );

        // Other clients exclude the shadow from their accessible frame.
        let frame = RawExtents {
            x: 0,
            y: 0,
            w: 480,
            h: 300,
        };
        let client = RectI::new(600, 375, 720, 450);
        let buffer = RectI::new(579, 357, 762, 494);
        assert_eq!(frame.local_bounds(client, Some(buffer), 1.5), client);
        let entry = RawExtents {
            x: 202,
            y: 213,
            w: 210,
            h: 40,
        };
        assert_eq!(
            entry.project(CoordType::Window, client, 1.5, output),
            RectI::new(903, 695, 315, 60)
        );
    }

    #[test]
    fn screen_and_client_extents_are_scaled_only_once() {
        let bounds = RectI::new(0, 0, 3840, 2160);
        let monitor = MonitorInfo {
            id: 0,
            device_name: "test-atspi".into(),
            bounds_phys: bounds,
            work_phys: bounds,
            scale: 2.0,
            hdr: None,
            native_handle: 1,
            adapter_luid: 0,
        };
        let client = RectI::new(200, 100, 800, 600);
        let child = RawExtents {
            x: 120,
            y: 70,
            w: 100,
            h: 40,
        };
        let monitors = &[monitor];
        let point = PointI { x: 240, y: 140 };
        let output = OutputRect::at_point(monitors, point);
        assert_eq!(child.coordinates(monitors), CoordType::Screen);
        assert_eq!(
            child.project(CoordType::Screen, client, 2.0, output),
            RectI::new(240, 140, 200, 80)
        );
        // The child centre is on a different output from the pointer.
        let crossing = RawExtents {
            x: -90,
            y: 70,
            w: 100,
            h: 40,
        };
        let client_origin = RectI::new(-200, 100, 400, 300);
        let screen = crossing.project(CoordType::Screen, client_origin, 2.0, output);
        assert_eq!(screen, RectI::new(-180, 140, 200, 80));
        let relative = RawExtents {
            x: 10,
            y: 20,
            ..crossing
        };
        assert_eq!(
            relative.project(CoordType::Window, client_origin, 2.0, output),
            screen
        );
        assert_eq!(screen.intersect(&bounds), RectI::new(0, 140, 20, 80));

        let local = RawExtents {
            x: 0,
            y: 0,
            ..child
        };
        assert_eq!(local.coordinates(monitors), CoordType::Window);
        assert_eq!(
            child.project(CoordType::Window, client, 2.0, output),
            RectI::new(440, 240, 200, 80)
        );
        assert_eq!(local.coordinates(&[]), CoordType::Screen);
        assert_eq!(
            child.project(
                CoordType::Screen,
                client,
                2.0,
                OutputRect::at_point(&[], point)
            ),
            RectI::new(120, 70, 100, 40)
        );
    }
}
