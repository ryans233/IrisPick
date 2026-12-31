//! Session selection and bounded Wayland registry discovery.

use std::ffi::OsStr;
use std::ops::RangeInclusive;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use wayland_backend::sys::client::Backend;
use wayland_client::backend::WaylandError;
use wayland_client::globals::{BindError, Global};
use wayland_client::protocol::{wl_callback, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use winit::event_loop::OwnedDisplayHandle;
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

struct Session {
    display: Option<PathBuf>,
    socket_id: Option<Result<String, String>>,
    x11: bool,
}

fn inherited_socket_id(value: &OsStr) -> Result<String, String> {
    let fd = value
        .to_str()
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|fd| *fd >= 0)
        .ok_or("invalid WAYLAND_SOCKET descriptor")?;
    // Validate before opening files which might reuse a stale descriptor.
    // SAFETY: the calls only fill the provided structures and never take
    // ownership of the untrusted descriptor. Read outputs only on success.
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let mut peer = std::mem::MaybeUninit::<libc::sockaddr_storage>::uninit();
    let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    unsafe {
        if libc::fstat(fd, stat.as_mut_ptr()) != 0
            || libc::getpeername(fd, peer.as_mut_ptr().cast(), &mut len) != 0
            || (*peer.as_ptr()).ss_family as i32 != libc::AF_UNIX
        {
            return Err("WAYLAND_SOCKET must be a connected Unix socket".into());
        }
        let stat = stat.assume_init();
        Ok(format!("socket-{}-{}", stat.st_dev, stat.st_ino))
    }
}

fn session() -> &'static Session {
    static SESSION: OnceLock<Session> = OnceLock::new();
    SESSION.get_or_init(|| {
        let value = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        let display = value("WAYLAND_DISPLAY").map(PathBuf::from);
        let socket_id = value("WAYLAND_SOCKET").map(|fd| inherited_socket_id(&fd));
        Session {
            x11: display.is_none() && socket_id.is_none() && value("DISPLAY").is_some(),
            display,
            socket_id,
        }
    })
}

pub(crate) fn remember_session() -> Result<(), String> {
    session().socket_id.clone().transpose().map(|_| ())
}

pub(crate) fn socket_session_id() -> Option<String> {
    session()
        .socket_id
        .as_ref()
        .and_then(|id| id.as_ref().ok())
        .cloned()
}

pub(crate) fn is_wayland() -> bool {
    session().display.is_some() || session().socket_id.is_some()
}

pub(crate) fn is_x11() -> bool {
    session().x11
}

// Keep the owning display alive as long as the foreign backend. An inherited
// Wayland fd carries one protocol stream and cannot be opened by two clients.
static WINDOW_DISPLAY: OnceLock<(OwnedDisplayHandle, Connection)> = OnceLock::new();
static HEADLESS: OnceLock<Result<Connection, String>> = OnceLock::new();

pub fn bind_display(display: OwnedDisplayHandle) {
    if let Ok(handle) = display.display_handle()
        && let RawDisplayHandle::Wayland(raw) = handle.as_raw()
    {
        // SAFETY: the handle is retained alongside the borrowed backend.
        let backend = unsafe { Backend::from_foreign_display(raw.display.as_ptr().cast()) };
        let _ = WINDOW_DISPLAY.set((display, Connection::from_backend(backend)));
    }
}

pub(crate) fn window_connection() -> Option<Connection> {
    WINDOW_DISPLAY.get().map(|(_, c)| c.clone())
}

pub(crate) fn connect() -> Result<Connection, String> {
    if let Some(id) = &session().socket_id {
        id.as_ref().map_err(Clone::clone)?;
        if let Some(conn) = window_connection() {
            return Ok(conn);
        }
        // CLI probes that never create a window own the inherited fd themselves.
        return HEADLESS
            .get_or_init(|| Connection::connect_to_env().map_err(|e| e.to_string()))
            .clone();
    }
    let mut path = session().display.clone().ok_or("no Wayland display")?;
    if !path.is_absolute() {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or("no absolute XDG_RUNTIME_DIR")?;
        path = runtime.join(path);
    }
    let socket = crate::connect_unix(&path, None).map_err(|e| e.to_string())?;
    Connection::from_socket(socket).map_err(|e| e.to_string())
}

pub(crate) fn setup_deadline() -> Instant {
    Instant::now() + Duration::from_secs(2)
}

#[derive(Default)]
struct SyncDone(bool);

impl Dispatch<wl_callback::WlCallback, ()> for SyncDone {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.0 = true;
    }
}

/// A plain blocking_dispatch can wait forever on a silent compositor.
/// Leave expiration to the caller's loop so it can destroy its frame, buffer
/// and pool through the same cleanup path as any other deadline expiration.
pub(crate) fn dispatch_before<S>(
    queue: &mut EventQueue<S>,
    state: &mut S,
    deadline: Instant,
) -> Result<(), String> {
    if queue.dispatch_pending(state).map_err(|e| e.to_string())? > 0 {
        return Ok(());
    }
    let events = match queue.flush() {
        Ok(()) => libc::POLLIN,
        Err(WaylandError::Io(err)) if err.kind() == std::io::ErrorKind::WouldBlock => {
            libc::POLLIN | libc::POLLOUT
        }
        Err(err) => return Err(err.to_string()),
    };
    let Some(guard) = queue.prepare_read() else {
        return Ok(());
    };
    let mut poll_fd = libc::pollfd {
        fd: guard.connection_fd().as_raw_fd(),
        events,
        revents: 0,
    };
    // A different reader on the window's display can drain the socket and
    // leave events in this queue. Check it even without a new fd notification.
    let wait = deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .clamp(1, 50) as i32;
    // The read guard owns the live borrowed fd for this poll call.
    let result = unsafe { libc::poll(&mut poll_fd, 1, wait) };
    if result < 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err.to_string());
        }
    } else if result > 0 && poll_fd.revents & !libc::POLLOUT != 0 {
        match guard.read() {
            Ok(_) => {}
            Err(WaylandError::Io(err)) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(err) => return Err(err.to_string()),
        }
        queue.dispatch_pending(state).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Register on the window thread, then wait on a separate queue so the host
/// can submit the buffer that commits the frame request.
pub(crate) struct FrameCallback {
    queue: EventQueue<SyncDone>,
    callback: wl_callback::WlCallback,
}

impl FrameCallback {
    pub(crate) fn request(conn: &Connection, surface: &wl_surface::WlSurface) -> Self {
        let queue = conn.new_event_queue();
        let callback = surface.frame(&queue.handle(), ());
        Self { queue, callback }
    }

    pub(crate) fn wait(mut self, deadline: Instant) -> Result<(), String> {
        wait_for_callback(&mut self.queue, deadline)
    }
}

impl Drop for FrameCallback {
    fn drop(&mut self) {
        // A surface closed before its first commit may never send done.
        if self.callback.is_alive()
            && let Some(backend) = self.callback.backend().upgrade()
        {
            let _ = backend.destroy_object(&self.callback.id());
        }
    }
}

fn wait_for_callback(queue: &mut EventQueue<SyncDone>, deadline: Instant) -> Result<(), String> {
    let mut done = SyncDone::default();
    while !done.0 {
        if Instant::now() >= deadline {
            return Err("Wayland sync timed out".into());
        }
        dispatch_before(queue, &mut done, deadline)?;
    }
    Ok(())
}

/// Implement display.sync on a separate queue so registry setup, output
/// discovery and capture use the same absolute deadline without a timer thread.
pub(crate) fn roundtrip<S>(
    conn: &Connection,
    queue: &mut EventQueue<S>,
    state: &mut S,
    deadline: Instant,
) -> Result<(), String> {
    let mut callbacks = conn.new_event_queue();
    conn.display().sync(&callbacks.handle(), ());
    wait_for_callback(&mut callbacks, deadline)?;
    queue
        .dispatch_pending(state)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[derive(Default)]
struct Globals(Vec<Global>);

impl Dispatch<wl_registry::WlRegistry, ()> for Globals {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => state.0.push(Global {
                name,
                interface,
                version,
            }),
            wl_registry::Event::GlobalRemove { name } => state.0.retain(|g| g.name != name),
            _ => {}
        }
    }
}

pub(crate) struct Registry {
    registry: wl_registry::WlRegistry,
    list: Vec<Global>,
}

impl Registry {
    pub(crate) fn registry(&self) -> &wl_registry::WlRegistry {
        &self.registry
    }

    pub(crate) fn list(&self) -> &[Global] {
        &self.list
    }

    pub(crate) fn bind<
        I: Proxy + 'static,
        S: Dispatch<I, U> + 'static,
        U: Send + Sync + 'static,
    >(
        &self,
        qh: &QueueHandle<S>,
        versions: RangeInclusive<u32>,
        data: U,
    ) -> Result<I, BindError> {
        let global = self
            .list
            .iter()
            .find(|g| g.interface == I::interface().name)
            .ok_or(BindError::NotPresent)?;
        let version = global
            .version
            .min(*versions.end())
            .min(I::interface().version);
        if version < *versions.start() {
            return Err(BindError::UnsupportedVersion);
        }
        Ok(self.registry.bind(global.name, version, qh, data))
    }
}

struct Listener {
    registry: wl_registry::WlRegistry,
    queue: EventQueue<Globals>,
    globals: Globals,
}

impl Listener {
    fn new(conn: &Connection) -> Self {
        let queue = conn.new_event_queue();
        let registry = conn.display().get_registry(&queue.handle(), ());
        Self {
            registry,
            queue,
            globals: Globals::default(),
        }
    }

    fn snapshot(&mut self, conn: &Connection, deadline: Instant) -> Result<Registry, String> {
        roundtrip(conn, &mut self.queue, &mut self.globals, deadline)?;
        Ok(Registry {
            registry: self.registry.clone(),
            list: self.globals.0.clone(),
        })
    }
}

pub(crate) fn registry_queue_init<S>(
    conn: &Connection,
    deadline: Instant,
) -> Result<(Registry, EventQueue<S>), String> {
    // Older compositors cannot destroy a registry until disconnect. Keep a
    // single listener for the process-wide display and drain hotplug updates.
    static WINDOW: OnceLock<Mutex<Listener>> = OnceLock::new();
    static PROBE: OnceLock<Mutex<Listener>> = OnceLock::new();
    let listener = if WINDOW_DISPLAY.get().is_some_and(|(_, c)| c == conn) {
        Some(&WINDOW)
    } else if HEADLESS
        .get()
        .is_some_and(|r| r.as_ref().ok() == Some(conn))
    {
        Some(&PROBE)
    } else {
        None
    };
    let registry = if let Some(listener) = listener {
        let listener = listener.get_or_init(|| Mutex::new(Listener::new(conn)));
        loop {
            match listener.try_lock() {
                Ok(mut listener) => break listener.snapshot(conn, deadline)?,
                Err(std::sync::TryLockError::Poisoned(e)) => {
                    break e.into_inner().snapshot(conn, deadline)?;
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return Err("Wayland registry busy".into());
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    } else {
        Listener::new(conn).snapshot(conn, deadline)?
    };
    Ok((registry, conn.new_event_queue()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn inherited_socket_must_be_connected_and_not_a_stale_fd() {
        for value in ["invalid", "-1", "2147483647"] {
            assert!(inherited_socket_id(OsStr::new(value)).is_err());
        }
        let file = std::fs::File::open("/dev/null").unwrap();
        assert!(inherited_socket_id(OsStr::new(&file.as_raw_fd().to_string())).is_err());
        let (fd, _peer) = UnixStream::pair().unwrap();
        assert!(inherited_socket_id(OsStr::new(&fd.as_raw_fd().to_string())).is_ok());
    }

    #[test]
    fn restored_pins_wait_for_their_own_frame_and_drop_timed_out_callbacks() {
        use std::io::Write;
        use wayland_client::protocol::wl_compositor;

        struct Surfaces;
        wayland_client::delegate_noop!(Surfaces: ignore wl_registry::WlRegistry);
        wayland_client::delegate_noop!(Surfaces: ignore wl_compositor::WlCompositor);
        wayland_client::delegate_noop!(Surfaces: ignore wl_surface::WlSurface);

        let (socket, mut peer) = UnixStream::pair().unwrap();
        let conn = Connection::from_socket(socket).unwrap();
        let queue = conn.new_event_queue::<Surfaces>();
        let qh = queue.handle();
        let registry = conn.display().get_registry(&qh, ());
        let compositor: wl_compositor::WlCompositor = registry.bind(1, 1, &qh, ());
        let first = compositor.create_surface(&qh, ());
        let second = compositor.create_surface(&qh, ());
        let hidden = FrameCallback::request(&conn, &first);
        let shown = FrameCallback::request(&conn, &second);
        let pending = hidden.callback.clone();
        conn.flush().unwrap();

        // Only the second of two restored pins receives wl_callback.done.
        let done = [shown.callback.id().protocol_id(), 12 << 16, 42];
        peer.write_all(
            &done
                .into_iter()
                .flat_map(u32::to_ne_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        shown.wait(setup_deadline()).unwrap();
        assert!(pending.is_alive());
        assert_eq!(
            hidden.wait(Instant::now()).unwrap_err(),
            "Wayland sync timed out"
        );
        assert!(!pending.is_alive());
    }

    #[test]
    fn registry_snapshots_track_hotplug_on_a_shared_connection() {
        use std::io::{Read, Write};
        let (socket, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let conn = Connection::from_socket(socket).unwrap();
        let responder = std::thread::spawn(move || {
            // A display.get_registry request and two display.sync requests.
            let mut request = [0u8; 12];
            peer.read_exact(&mut request).unwrap();
            let registry = u32::from_ne_bytes(request[8..12].try_into().unwrap());
            for add in [true, false] {
                peer.read_exact(&mut request).unwrap();
                let callback = u32::from_ne_bytes(request[8..12].try_into().unwrap());
                let mut reply: Vec<u32> = if add {
                    // registry.global(42, "wl_output", 4)
                    vec![
                        registry,
                        32 << 16,
                        42,
                        10,
                        u32::from_ne_bytes(*b"wl_o"),
                        u32::from_ne_bytes(*b"utpu"),
                        u32::from_ne_bytes(*b"t\0\0\0"),
                        4,
                    ]
                } else {
                    vec![registry, (12 << 16) | 1, 42]
                };
                reply.extend([callback, 12 << 16, 0]);
                peer.write_all(
                    &reply
                        .into_iter()
                        .flat_map(u32::to_ne_bytes)
                        .collect::<Vec<_>>(),
                )
                .unwrap();
            }
            peer
        });
        let mut listener = Listener::new(&conn);
        let snapshot = listener.snapshot(&conn, setup_deadline()).unwrap();
        assert_eq!(snapshot.list().len(), 1);
        assert_eq!(snapshot.list()[0].interface, "wl_output");
        assert_eq!(snapshot.list()[0].name, 42);
        assert!(
            listener
                .snapshot(&conn, setup_deadline())
                .unwrap()
                .list()
                .is_empty()
        );
        responder.join().unwrap();
    }

    #[test]
    fn silent_compositor_does_not_block_registry_setup() {
        let (socket, _peer) = UnixStream::pair().unwrap();
        let conn = Connection::from_socket(socket).unwrap();
        let start = Instant::now();
        let result = registry_queue_init::<()>(&conn, start + Duration::from_millis(40));
        assert_eq!(result.err().as_deref(), Some("Wayland sync timed out"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
