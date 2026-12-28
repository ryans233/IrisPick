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
use atspi::proxy::bus::{BusProxy, StatusProxy};
use atspi::proxy::component::ComponentProxy;
use atspi::{CoordType, ObjectRefOwned, State};
use iris_core::frame::MonitorInfo;
use iris_core::geometry::RectI;
use iris_element::{DetectionPolicy, PointI};
use zbus::names::BusName;
use zbus::proxy::CacheProperties;

use crate::ui_detect::WindowEntry;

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
        self.w > 0 && self.h > 0 && self.x > i32::MIN / 2 && self.y > i32::MIN / 2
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
    /// Connect to the accessibility bus (starting it if necessary) and ensure
    /// toolkits expose their accessibility trees.
    pub fn connect() -> Option<Self> {
        block_on_timeout(ATSPI_TIMEOUT * 2, Self::connect_async()).flatten()
    }

    async fn connect_async() -> Option<Self> {
        let session = zbus::Connection::session().await.ok()?;
        if let Ok(status) = StatusProxy::new(&session).await {
            let _ = status.set_is_enabled(true).await;
        }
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
        let logical_point = (
            (point.x - window.client_rect.x) as f64 / scale,
            (point.y - window.client_rect.y) as f64 / scale,
        );
        let logical_size = (
            window.client_rect.w as f64 / scale,
            window.client_rect.h as f64 / scale,
        );

        // Pick the app frame matching this compositor window.
        let mut frame: Option<(ObjectRefOwned, RawExtents)> = None;
        let mut best_score = f64::INFINITY;
        for child in children {
            if child.is_null() {
                continue;
            }
            let Some(proxy) = self.object_accessible(&child).await else {
                continue;
            };
            let Some(extents) = self.extents(&proxy).await else {
                continue;
            };
            if !extents.is_valid() {
                continue;
            }
            let size_diff = (extents.w as f64 - logical_size.0).abs()
                + (extents.h as f64 - logical_size.1).abs();
            let local_contains = logical_point.0 >= extents.x as f64
                && logical_point.0 < (extents.x + extents.w) as f64
                && logical_point.1 >= extents.y as f64
                && logical_point.1 < (extents.y + extents.h) as f64;
            let score = size_diff + if local_contains { 0.0 } else { 100_000.0 };
            if score < best_score {
                best_score = score;
                frame = Some((child, extents));
            }
        }
        let (frame_ref, frame_extents) = frame?;
        let global_local = frame_extents.x.abs() > 2 || frame_extents.y.abs() > 2;
        let frame_proxy = self.object_accessible(&frame_ref).await?;

        let mut candidates = Vec::new();
        let mut stack = vec![(frame_ref, frame_proxy, 0usize)];
        let mut visited = 0usize;
        while let Some((obj_ref, proxy, depth)) = stack.pop() {
            if depth > policy.max_depth || visited >= policy.node_limit {
                break;
            }
            visited += 1;
            let extents = match self.extents(&proxy).await {
                Some(extents) => extents,
                _ => continue,
            };
            let valid = extents.is_valid();
            let rect = if valid {
                let rect = if global_local {
                    let x = (extents.x as f64 * scale).round() as i32;
                    let y = (extents.y as f64 * scale).round() as i32;
                    let w = (extents.w as f64 * scale).round() as i32;
                    let h = (extents.h as f64 * scale).round() as i32;
                    logical_to_physical(RectI::new(x, y, w, h), monitors)
                } else {
                    let x = window.client_rect.x + (extents.x as f64 * scale).round() as i32;
                    let y = window.client_rect.y + (extents.y as f64 * scale).round() as i32;
                    let w = (extents.w as f64 * scale).round() as i32;
                    let h = (extents.h as f64 * scale).round() as i32;
                    RectI::new(x, y, w, h)
                }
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

    async fn extents(&self, accessible: &AccessibleProxy<'_>) -> Option<RawExtents> {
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
        let (x, y, w, h) = component.get_extents(CoordType::Screen).await.ok()?;
        Some(RawExtents { x, y, w, h })
    }
}

fn logical_to_physical(rect: RectI, monitors: &[MonitorInfo]) -> RectI {
    let cx = rect.x as f64 + rect.w as f64 * 0.5;
    let cy = rect.y as f64 + rect.h as f64 * 0.5;
    for monitor in monitors {
        let scale = f64::from(monitor.scale.max(0.5));
        let logical = RectI::new(
            (f64::from(monitor.bounds_phys.x) / scale).round() as i32,
            (f64::from(monitor.bounds_phys.y) / scale).round() as i32,
            (f64::from(monitor.bounds_phys.w) / scale).round() as i32,
            (f64::from(monitor.bounds_phys.h) / scale).round() as i32,
        );
        if logical.contains(cx as i32, cy as i32) {
            let origin_x = monitor.bounds_phys.x as f64;
            let origin_y = monitor.bounds_phys.y as f64;
            let logical_origin_x = origin_x / scale;
            let logical_origin_y = origin_y / scale;
            return RectI::new(
                (origin_x + (f64::from(rect.x) - logical_origin_x) * scale).round() as i32,
                (origin_y + (f64::from(rect.y) - logical_origin_y) * scale).round() as i32,
                (f64::from(rect.w) * scale).round() as i32,
                (f64::from(rect.h) * scale).round() as i32,
            );
        }
    }
    rect
}
