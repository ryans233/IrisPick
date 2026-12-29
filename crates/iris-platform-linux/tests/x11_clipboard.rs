//! Selection ownership regression test. Run in a private Xvfb display.
#![cfg(target_os = "linux")]

use x11rb::protocol::xproto::ConnectionExt;

#[test]
#[ignore = "writes to the X11 clipboard, run only inside Xvfb"]
fn clipboard_outlives_capture_backend() {
    assert!(std::env::var_os("WAYLAND_DISPLAY").is_none());
    let (conn, _) = x11rb::connect(None).unwrap();
    let atom = conn
        .intern_atom(false, b"CLIPBOARD")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let owner = || {
        conn.get_selection_owner(atom)
            .unwrap()
            .reply()
            .unwrap()
            .owner
    };
    let service = iris_platform_linux::platform().unwrap();
    // A resident uses a process-owned selection. Closing the last overlay can
    // drop every reference to the platform when the park duration is zero.
    std::env::var("DISPLAY").expect("a private X11 display");
    assert!(iris_platform_linux::acquire_single_instance().unwrap());
    let _resident =
        iris_platform_linux::service::PlatformService::start(|_| {}, Default::default()).unwrap();
    let text = "IrisPick selection test";
    service.clipboard.copy_text(text).unwrap();
    let active = owner();
    assert_ne!(active, x11rb::NONE);
    drop(service);
    assert_eq!(owner(), active);
    let next = iris_platform_linux::platform().unwrap();
    assert_eq!(next.clipboard.read_text().unwrap(), text);
}
