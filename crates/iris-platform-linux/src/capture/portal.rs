//! xdg-desktop-portal capture: ScreenCast/PipeWire and portal screenshots.

use std::os::fd::AsRawFd;
#[cfg(feature = "wgpu-backend")]
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
#[cfg(feature = "wgpu-backend")]
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use iris_core::frame::{CapturedFrame, MonitorInfo};
use iris_core::geometry::RectI;
use iris_core::pin::decode_image_bytes;
use iris_platform::CaptureError;

use super::buffers::rgba_to_bgra_frame;
use super::kwin::try_capture_kwin_screenshot2;
use super::{
    CaptureReply, GST_TIMEOUT, KwinCapture, MAX_CAPTURE_BYTES, PORTAL_AUTH_TIMEOUT,
    WaylandCaptureCache, block_on_timeout, finish_capture, read_limited, requested_encoding,
    run_command_bounded,
};

// ---------------------------------------------------------------------------
// Tier 3: xdg-desktop-portal (ScreenCast/PipeWire or Screenshot)
// ---------------------------------------------------------------------------

pub(super) fn screencast_token_path(monitor: &MonitorInfo, single: bool) -> Option<PathBuf> {
    let dir = iris_core::color::app_data_dir()?;
    if single {
        return Some(dir.join("screencast_token"));
    }
    // Connector names come from the compositor. Encode the bytes to keep
    // each grant scoped to a single output without interpreting path syntax.
    let key: String = monitor
        .device_name
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Some(dir.join(format!("screencast_token_{key}")))
}

pub(super) fn load_screencast_token(path: Option<&PathBuf>) -> Option<String> {
    let token = std::fs::read_to_string(path?).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

pub(super) fn save_screencast_token(path: Option<PathBuf>, token: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(path) = path {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
        {
            let _ = file.write_all(token.as_bytes());
        }
    }
}

pub(super) fn portal_error(stage: &str, err: ashpd::Error) -> CaptureError {
    use ashpd::{Error, PortalError, desktop::ResponseError};
    // Some proxy calls return a raw D-Bus method error even for a known
    // portal response. Decode it before deciding whether another API may run.
    let err = match err {
        Error::Zbus(e) | Error::Portal(PortalError::ZBus(e)) => Error::Portal(PortalError::from(e)),
        err => err,
    };
    match &err {
        Error::NoResponse
        | Error::Response(ResponseError::Cancelled)
        | Error::Portal(PortalError::Cancelled(_) | PortalError::WindowDestroyed(_)) => {
            CaptureError::Cancelled
        }
        Error::Portal(PortalError::NotAllowed(_)) => CaptureError::PermissionDenied,
        Error::Portal(PortalError::ZBus(e)) if dbus_access_denied(e) => {
            CaptureError::PermissionDenied
        }
        // Code 2 represents an interaction that ended without granting access.
        // Do not open a second permission prompt in that case.
        Error::Response(ResponseError::Other) => CaptureError::PermissionDenied,
        _ => CaptureError::Backend(format!("{stage}: {err}")),
    }
}

pub(super) fn dbus_access_denied(err: &zbus::Error) -> bool {
    match err {
        zbus::Error::MethodError(name, ..) => {
            name.as_str() == "org.freedesktop.DBus.Error.AccessDenied"
        }
        zbus::Error::FDO(inner) => matches!(**inner, zbus::fdo::Error::AccessDenied(_)),
        _ => false,
    }
}

pub(super) fn remaining(deadline: Instant) -> Result<Duration, CaptureError> {
    deadline
        .checked_duration_since(Instant::now())
        .ok_or(CaptureError::Timeout)
}

/// Poll revocation first. A disappearing session can also make the pending
/// method fail, which must not be mistaken for permission to retry.
pub(super) async fn portal_until<T>(
    deadline: Instant,
    cancelled: impl Future<Output = ()>,
    work: impl Future<Output = Result<T, CaptureError>>,
) -> Result<T, CaptureError> {
    use futures_lite::future::or;
    remaining(deadline)?;
    let stop = async {
        cancelled.await;
        Err(CaptureError::Cancelled)
    };
    let expired = async {
        async_io::Timer::at(deadline).await;
        Err(CaptureError::Timeout)
    };
    or(or(stop, expired), work).await
}

pub(super) fn capture_portal(
    monitor: &MonitorInfo,
    deadline: Instant,
    cache: &mut WaylandCaptureCache,
    handoff: Option<&CaptureReply>,
    kwin: KwinCapture,
) -> Result<Option<CapturedFrame>, CaptureError> {
    // The user can select another output in the portal. Keep its identity
    // through any technical fallback and never silently switch back.
    let mut target = monitor.clone();
    let result = block_on_timeout(
        remaining(deadline)?,
        capture_portal_screencast(&mut target, deadline, cache, handoff),
    );
    if result.is_err() {
        cache.portal = None;
    }
    match result {
        Err(CaptureError::Backend(err)) => {
            log::debug!("ScreenCast portal capture unavailable ({err})");
            if kwin == KwinCapture::AfterScreenCast {
                // Only technical failure may switch backends, using the
                // output the user selected in the portal if it was resolved.
                match try_capture_kwin_screenshot2(&target, deadline) {
                    Ok(frame) => return finish_capture("KWin ScreenShot2", frame).map(Some),
                    Err(err) => log::debug!("KWin ScreenShot2 unavailable ({err})"),
                }
            }
            let deadline = deadline.min(Instant::now() + PORTAL_AUTH_TIMEOUT);
            block_on_timeout(
                remaining(deadline)?,
                capture_portal_screenshot(&target, deadline),
            )
            .map(Some)
        }
        result => result,
    }
}

/// ScreenCast positions and sizes use compositor coordinates. A missing
/// position is safe only when the remaining metadata identifies one output.
/// An opaque stream or mapping ID is not a connector name.
pub(super) fn stream_monitor(
    monitors: &[MonitorInfo],
    position: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
) -> Option<&MonitorInfo> {
    let mut candidates = monitors.iter().filter(|monitor| {
        let r = crate::display::logical_bounds(monitor);
        position.is_none_or(|pos| pos == (r.x, r.y))
            && size.is_none_or(|dimensions| dimensions == (r.w, r.h))
    });
    let selected = candidates.next()?;
    candidates.next().is_none().then_some(selected)
}

/// An offered texture already defines the output, dimensions and color mode.
/// Read one new CPU frame from the authorized node without reopening the picker.
#[cfg(feature = "wgpu-backend")]
pub(super) async fn retry_linear_capture(
    remote: impl Future<Output = Result<OwnedFd, CaptureError>>,
    mode: crate::pipewire_capture::CaptureMode,
    node_id: u32,
    monitor: &MonitorInfo,
    deadline: Instant,
) -> Result<Arc<[u8]>, String> {
    use crate::pipewire_capture::{self, Modifiers, Outcome};
    // Let the surrounding portal watcher process queued revocations.
    futures_lite::future::yield_now().await;
    let fd = remote.await.map_err(|e| e.to_string())?;
    let budget = remaining(deadline).map_err(|e| e.to_string())?;
    let outcome = pipewire_capture::capture(
        pipewire_capture::FormatRequest::Exact(mode),
        fd,
        node_id,
        monitor,
        budget,
        None,
        &Modifiers::default(),
    )
    .await?;
    futures_lite::future::yield_now().await;
    let Outcome::Cpu(frame) = outcome else {
        return Err("expected a CPU frame from PipeWire".into());
    };
    finish_capture("ScreenCast / PipeWire", frame)
        .map(|frame| frame.bytes)
        .map_err(|err| err.to_string())
}

pub(super) async fn capture_portal_screencast(
    monitor: &mut MonitorInfo,
    deadline: Instant,
    cache: &mut WaylandCaptureCache,
    handoff: Option<&CaptureReply>,
) -> Result<Option<CapturedFrame>, CaptureError> {
    use ashpd::desktop::PersistMode;
    use ashpd::desktop::screencast::{CursorMode, SourceType};

    cache.prepare_portal().await?;
    let proxy = cache.portal.as_ref().expect("portal prepared");
    // Reserve part of the same request budget for closing the session even
    // if the picker stalls or a PipeWire remote never arrives.
    let deadline = deadline - Duration::from_secs(2);
    remaining(deadline)?;
    let mut owners = proxy
        .receive_owner_changed()
        .await
        .map_err(|err| portal_error("screencast owner", err.into()))?;
    let session = portal_until(
        deadline,
        async {
            owners.next().await;
        },
        async {
            proxy
                .create_session()
                .await
                .map_err(|err| portal_error("screencast session", err))
        },
    )
    .await?;
    let capture = async {
        let monitors = crate::display::monitors();
        if !monitors.iter().any(|m| {
            m.device_name == monitor.device_name && m.native_handle == monitor.native_handle
        }) {
            return Err(CaptureError::NoMonitor);
        }
        let token_path = screencast_token_path(monitor, monitors.len() == 1);
        let saved_token = load_screencast_token(token_path.as_ref());
        let authorize = async {
            proxy
                .select_sources(
                    &session,
                    CursorMode::Hidden,
                    SourceType::Monitor.into(),
                    false,
                    saved_token.as_deref(),
                    PersistMode::ExplicitlyRevoked,
                )
                .await
                .and_then(|request| request.response())
                .map_err(|err| portal_error("screencast select", err))?;
            proxy
                .start(&session, None)
                .await
                .and_then(|request| request.response())
                .map_err(|err| portal_error("screencast start", err))
        };
        let response = futures_lite::future::or(authorize, async {
            async_io::Timer::after(PORTAL_AUTH_TIMEOUT).await;
            Err(CaptureError::Timeout)
        })
        .await;
        // Restore tokens are single use. Store the replacement only after
        // resolving the authorized output, including when its position changed.
        if saved_token.is_some()
            && let Some(path) = token_path
        {
            let _ = std::fs::remove_file(path);
        }
        let response = response?;
        let [stream] = response.streams() else {
            return Err(CaptureError::NoMonitor);
        };
        if stream
            .source_type()
            .is_some_and(|ty| ty != SourceType::Monitor)
        {
            return Err(CaptureError::NoMonitor);
        }
        let monitors = crate::display::monitors();
        let selected = stream_monitor(&monitors, stream.position(), stream.size())
            .ok_or(CaptureError::NoMonitor)?;
        if saved_token.is_some() && selected.device_name != monitor.device_name {
            log::warn!(
                "restored ScreenCast output differs from requested monitor; select it again"
            );
            return Err(CaptureError::NoMonitor);
        }
        if let Some(token) = response.restore_token() {
            save_screencast_token(screencast_token_path(selected, monitors.len() == 1), token);
        }
        *monitor = selected.clone();
        let node_id = stream.pipe_wire_node_id();

        // A duplicated fd shares the same PipeWire protocol state. Reopen
        // the remote for every new client, including SDR and GStreamer.
        let open_remote = || async {
            proxy
                .open_pipe_wire_remote(&session)
                .await
                .map_err(|err| portal_error("open_pipe_wire_remote", err))
        };
        use crate::pipewire_capture::{self, Modifiers, Outcome};
        let encoding = requested_encoding(monitor);
        for &offer in pipewire_capture::FormatRequest::attempts(encoding) {
            #[cfg(feature = "wgpu-backend")]
            let mut modifiers = handoff
                .map(|_| Modifiers::for_monitor(offer, monitor))
                .unwrap_or_default();
            #[cfg(not(feature = "wgpu-backend"))]
            let mut modifiers = Modifiers::default();
            loop {
                let fd = open_remote().await?;
                let budget = remaining(deadline)?;
                match pipewire_capture::capture(
                    offer, fd, node_id, monitor, budget, handoff, &modifiers,
                )
                .await
                {
                    Ok(Outcome::Cpu(frame)) => {
                        return finish_capture("ScreenCast / PipeWire", frame).map(Some);
                    }
                    #[cfg(feature = "wgpu-backend")]
                    Ok(Outcome::Delivered) => return Ok(None),
                    #[cfg(feature = "wgpu-backend")]
                    Ok(Outcome::RetryLinear(request, reason, mode)) => {
                        log::debug!(
                            "retrying {} capture with CPU pixels after DMA-BUF import failed ({reason})",
                            mode.label()
                        );
                        let fallback =
                            retry_linear_capture(open_remote(), mode, node_id, monitor, deadline)
                                .await;
                        request.fallback(reason, fallback);
                        return Ok(None);
                    }
                    Err(err) => {
                        log::debug!("native PipeWire {} capture failed ({err})", offer.label());
                        if modifiers.is_empty() {
                            break;
                        }
                        // Retry a rejected layout in the same color mode
                        // before negotiating a lower precision stream.
                        modifiers = Modifiers::default();
                        futures_lite::future::yield_now().await;
                    }
                }
            }
        }
        let pw_fd = open_remote().await?;
        let remote_fd = pw_fd.as_raw_fd();
        let mut cmd = Command::new("gst-launch-1.0");
        // Make the portal fd inheritable only in this child, never in
        // concurrent clipboard helpers. fcntl is async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(remote_fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd.args([
            "-q",
            "pipewiresrc",
            &format!("fd={remote_fd}"),
            &format!("path={node_id}"),
            "num-buffers=1",
            "!",
            "videoconvert",
            "!",
            "pngenc",
            "snapshot=true",
            "!",
            "fdsink",
            "fd=1",
        ]);
        let stdout = run_command_bounded(
            &mut cmd,
            remaining(deadline)?.min(GST_TIMEOUT),
            MAX_CAPTURE_BYTES,
        )
        .map_err(|err| CaptureError::Backend(format!("gst-launch-1.0: {err}")))?;
        drop(pw_fd);
        let image = decode_image_bytes(&stdout).map_err(CaptureError::Backend)?;
        finish_capture(
            "ScreenCast / GStreamer",
            rgba_to_bgra_frame(&image.rgba, image.width, image.height, monitor),
        )
        .map(Some)
    };
    let watch = async {
        let mut closed = crate::portal::session_closed(proxy, &session)
            .await
            .map_err(|err| portal_error("screencast closed", err.into()))?;
        portal_until(
            deadline,
            async {
                closed.next().await;
            },
            async {
                let result = capture.await;
                // PipeWire and GStreamer perform a bounded synchronous read.
                // Drain revocations queued during it before deciding to retry.
                if !matches!(result, Ok(None)) {
                    futures_lite::future::yield_now().await;
                }
                result
            },
        )
        .await
    };
    let result = portal_until(
        deadline,
        async {
            owners.next().await;
        },
        watch,
    )
    .await;
    let close = portal_until(
        Instant::now() + Duration::from_millis(750),
        std::future::pending(),
        async {
            session
                .close()
                .await
                .map_err(|err| portal_error("screencast close", err))
        },
    )
    .await;
    if let Err(err) = close {
        log::debug!("closing ScreenCast session: {err}");
    }
    result
}

pub(super) fn crop_rgba_to_monitor(
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    bounds: RectI,
) -> Option<(u32, u32, Vec<u8>)> {
    let crop_x = u32::try_from(bounds.x).ok()?;
    let crop_y = u32::try_from(bounds.y).ok()?;
    let crop_w = bounds.width_u32();
    let crop_h = bounds.height_u32();
    if (img_w > crop_w || img_h > crop_h)
        && crop_w > 0
        && crop_h > 0
        && crop_x.checked_add(crop_w)? <= img_w
        && crop_y.checked_add(crop_h)? <= img_h
        && (img_w as usize)
            .checked_mul(img_h as usize)?
            .checked_mul(4)?
            <= rgba.len()
    {
        let mut cropped = vec![0u8; crop_w as usize * crop_h as usize * 4];
        let row_bytes = crop_w as usize * 4;
        for row in 0..crop_h as usize {
            let src_start = ((crop_y as usize + row) * img_w as usize + crop_x as usize) * 4;
            let dst_start = row * row_bytes;
            cropped[dst_start..dst_start + row_bytes]
                .copy_from_slice(&rgba[src_start..src_start + row_bytes]);
        }
        return Some((crop_w, crop_h, cropped));
    }
    None
}

/// A Screenshot portal image has no output metadata. Only crop when the
/// desktop extent agrees with the pixels and this output still exists.
pub(super) fn screenshot_bounds(
    monitors: &[MonitorInfo],
    monitor: &MonitorInfo,
    width: u32,
    height: u32,
) -> Option<RectI> {
    let bounds = monitor.bounds_phys;
    let current = monitors.iter().find(|m| {
        m.device_name == monitor.device_name && m.native_handle == monitor.native_handle
    })?;
    if current.bounds_phys != bounds
        || monitors.iter().any(|m| {
            m.native_handle != monitor.native_handle && !m.bounds_phys.intersect(&bounds).is_empty()
        })
    {
        return None;
    }
    let left = monitors.iter().map(|m| m.bounds_phys.x).min()?;
    let top = monitors.iter().map(|m| m.bounds_phys.y).min()?;
    let right = monitors.iter().map(|m| m.bounds_phys.right()).max()?;
    let bottom = monitors.iter().map(|m| m.bounds_phys.bottom()).max()?;
    if (right.abs_diff(left), bottom.abs_diff(top)) != (width, height) {
        return None;
    }
    Some(RectI::new(
        bounds.x.checked_sub(left)?,
        bounds.y.checked_sub(top)?,
        bounds.w,
        bounds.h,
    ))
}

/// Keep the request handle while the picker is open. The high-level
/// Screenshot builder returns its handle only after receiving Response.
/// A dedicated connection also cancels a request if the initial method call
/// itself stalls, independently of long-lived GlobalShortcuts sessions.
pub(super) async fn request_screenshot(
    conn: &zbus::Connection,
    deadline: Instant,
) -> Result<ashpd::desktop::screenshot::Screenshot, CaptureError> {
    use ashpd::desktop::{Response, screenshot::Screenshot};
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedObjectPath, Value};

    const DEST: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const REQUEST: &str = "org.freedesktop.portal.Request";
    let error = |err: zbus::Error| portal_error("screenshot portal", err.into());
    if !ashpd::is_sandboxed().await
        && let Err(err) = conn
            .call_method(
                Some(DEST),
                PATH,
                Some("org.freedesktop.host.portal.Registry"),
                "Register",
                &(crate::service::APP_ID, HashMap::<&str, Value<'_>>::new()),
            )
            .await
    {
        log::debug!("screenshot portal registration skipped: {err}");
    }
    let proxy = zbus::Proxy::new(conn, DEST, PATH, "org.freedesktop.portal.Screenshot")
        .await
        .map_err(error)?;
    let mut owners = proxy.receive_owner_changed().await.map_err(error)?;
    // Subscribe before Screenshot so even an immediate response is queued.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(DEST)
        .map_err(error)?
        .interface(REQUEST)
        .map_err(error)?
        .member("Response")
        .map_err(error)?
        .build();
    let mut responses = zbus::MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(error)?;
    let options = HashMap::from([
        ("modal", Value::Bool(false)),
        ("interactive", Value::Bool(false)),
    ]);
    let reply = proxy
        .call_method("Screenshot", &("", options))
        .await
        .map_err(error)?;
    let handle: OwnedObjectPath = reply.body().deserialize().map_err(error)?;
    let sender = reply
        .header()
        .sender()
        .cloned()
        .ok_or(CaptureError::Cancelled)?;
    let wait = async {
        while let Some(next) = responses.next().await {
            let msg = next.map_err(error)?;
            let header = msg.header();
            if header.path() == Some(&*handle) && header.sender() == Some(&sender) {
                return match msg
                    .body()
                    .deserialize::<Response<Screenshot>>()
                    .map_err(error)?
                {
                    Response::Ok(image) => Ok(image),
                    Response::Err(err) => Err(portal_error("screenshot portal", err.into())),
                };
            }
        }
        Err(CaptureError::Cancelled)
    };
    let result = portal_until(
        deadline,
        async {
            owners.next().await;
        },
        wait,
    )
    .await;
    if matches!(result, Err(CaptureError::Timeout)) {
        let _ = conn
            .call_method(Some(sender), handle, Some(REQUEST), "Close", &())
            .await;
    }
    result
}

pub(super) async fn capture_portal_screenshot(
    monitor: &MonitorInfo,
    deadline: Instant,
) -> Result<CapturedFrame, CaptureError> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|err| portal_error("screenshot bus", err.into()))?;
    let response = portal_until(
        deadline - Duration::from_millis(250),
        std::future::pending(),
        request_screenshot(&conn, deadline - Duration::from_millis(750)),
    )
    .await;
    let _ = conn.close().await;
    let response = response?;
    let path = response
        .uri()
        .to_file_path()
        .map_err(|_| CaptureError::Backend("screenshot portal returned non-file URI".into()))?;
    use std::os::unix::fs::OpenOptionsExt;
    let bytes = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&path)
        .and_then(|file| read_limited(file, MAX_CAPTURE_BYTES, deadline))
        .map_err(|err| CaptureError::Backend(format!("read portal screenshot: {err}")));
    let _ = std::fs::remove_file(&path);
    let image = decode_image_bytes(&bytes?).map_err(CaptureError::Backend)?;

    let bounds = screenshot_bounds(
        &crate::display::monitors(),
        monitor,
        image.width,
        image.height,
    )
    .ok_or(CaptureError::NoMonitor)?;
    let frame = if (bounds.width_u32(), bounds.height_u32()) == (image.width, image.height) {
        rgba_to_bgra_frame(&image.rgba, image.width, image.height, monitor)
    } else {
        let (w, h, cropped) = crop_rgba_to_monitor(&image.rgba, image.width, image.height, bounds)
            .ok_or(CaptureError::NoMonitor)?;
        rgba_to_bgra_frame(&cropped, w, h, monitor)
    };
    finish_capture("Screenshot portal", frame)
}
