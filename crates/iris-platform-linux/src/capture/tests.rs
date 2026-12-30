use std::os::fd::AsRawFd;
use std::process::Command;
use std::time::{Duration, Instant};

use iris_core::color::ColorState;
use iris_core::frame::{FrameFormat, HdrCaptureEncoding, MonitorInfo};
use iris_core::geometry::RectI;
use iris_platform::CaptureError;
use wayland_client::protocol::wl_output::Transform;
use wayland_client::protocol::wl_shm;

use super::buffers::{ShmSlot, bgra_frame, convert_shm_to_bgra8, read_dmabuf, wait_dmabuf};
use super::kwin::qimage_to_bgra8;
use super::portal::{
    crop_rgba_to_monitor, portal_error, portal_until, screenshot_bounds, stream_monitor,
};
use super::wayland_direct::output_matches;
use super::{KwinCapture, kwin_route, read_limited, requested_encoding, run_command_bounded};

fn test_monitor(id: u32, bounds: RectI, scale: f32) -> MonitorInfo {
    MonitorInfo {
        id,
        device_name: format!("DP-{id}"),
        bounds_phys: bounds,
        work_phys: bounds,
        scale,
        hdr: None,
        native_handle: id as isize,
        adapter_luid: 0,
    }
}

#[test]
fn output_identity_requires_current_connector_and_global() {
    let m = test_monitor(5, RectI::new(0, 0, 1280, 800), 1.0);
    assert!(output_matches(Some("DP-5"), 5, &m));
    assert!(output_matches(None, 5, &m));
    assert!(!output_matches(Some("DP-5"), 6, &m));
    assert!(!output_matches(Some("DP-6"), 5, &m));
    assert!(!output_matches(None, 6, &m));
}

#[test]
fn portal_stream_uses_logical_coordinates_and_requires_a_unique_match() {
    let monitors = [
        test_monitor(1, RectI::new(0, 0, 3840, 2160), 2.0),
        test_monitor(2, RectI::new(-1920, 0, 1920, 1080), 1.0),
    ];
    assert_eq!(
        stream_monitor(&monitors, Some((-1920, 0)), Some((1920, 1080))),
        Some(&monitors[1])
    );
    assert_eq!(
        stream_monitor(&monitors, Some((0, 0)), Some((1920, 1080))),
        Some(&monitors[0])
    );
    assert_eq!(
        stream_monitor(&monitors, Some((0, 0)), Some((3840, 2160))),
        None
    );
    assert_eq!(stream_monitor(&monitors, None, Some((1920, 1080))), None);
    assert_eq!(stream_monitor(&monitors, None, None), None);
    assert_eq!(
        stream_monitor(&monitors[..1], None, None),
        Some(&monitors[0])
    );
    assert_eq!(stream_monitor(&monitors, Some((1920, 0)), None), None);
}

#[test]
fn portal_denial_and_cancellation_do_not_request_another_grant() {
    use ashpd::{Error, PortalError, desktop::ResponseError};
    let call = zbus::Message::method_call("/", "Start")
        .unwrap()
        .build(&())
        .unwrap();
    let method_error = |name: &str| {
        let reply = zbus::Message::error(&call.header(), name)
            .unwrap()
            .build(&"")
            .unwrap();
        Error::Zbus(zbus::Error::from(reply))
    };
    for error in [
        Error::NoResponse,
        Error::Response(ResponseError::Cancelled),
        Error::Portal(PortalError::Cancelled(String::new())),
        Error::Portal(PortalError::WindowDestroyed(String::new())),
        method_error("org.freedesktop.portal.Error.Cancelled"),
        method_error("org.freedesktop.portal.Error.WindowDestroyed"),
    ] {
        assert!(matches!(
            portal_error("test", error),
            CaptureError::Cancelled
        ));
    }
    for error in [
        Error::Response(ResponseError::Other),
        Error::Portal(PortalError::NotAllowed(String::new())),
        method_error("org.freedesktop.portal.Error.NotAllowed"),
        method_error("org.freedesktop.DBus.Error.AccessDenied"),
        Error::Zbus(zbus::Error::FDO(Box::new(zbus::fdo::Error::AccessDenied(
            String::new(),
        )))),
    ] {
        assert!(matches!(
            portal_error("test", error),
            CaptureError::PermissionDenied
        ));
    }
    assert!(matches!(
        portal_error("test", Error::RequiresVersion(4, 1)),
        CaptureError::Backend(_)
    ));
}

#[test]
fn portal_session_closure_precedes_fallback_and_stalls_time_out() {
    use futures_lite::future::{block_on, pending, ready};
    let deadline = Instant::now() + Duration::from_secs(1);
    let failed = ready(Err::<(), _>(CaptureError::Backend("disconnected".into())));
    assert!(matches!(
        block_on(portal_until(deadline, ready(()), failed)),
        Err(CaptureError::Cancelled)
    ));
    assert!(block_on(portal_until(deadline, pending(), ready(Ok(())))).is_ok());
    let short = Instant::now() + Duration::from_millis(5);
    assert!(matches!(
        block_on(portal_until::<()>(short, pending(), pending())),
        Err(CaptureError::Timeout)
    ));
}

#[test]
fn screenshot_desktop_origin_includes_outputs_above_and_to_the_left() {
    let monitors = [
        test_monitor(1, RectI::new(0, 0, 2, 2), 1.0),
        test_monitor(2, RectI::new(-2, -1, 2, 2), 1.0),
    ];
    let mut image = vec![0; 4 * 3 * 4];
    image[24..28].copy_from_slice(&[1, 2, 3, 255]);
    let bounds = screenshot_bounds(&monitors, &monitors[0], 4, 3).unwrap();
    assert_eq!(bounds, RectI::new(2, 1, 2, 2));
    let (_, _, cropped) = crop_rgba_to_monitor(&image, 4, 3, bounds).unwrap();
    assert_eq!(&cropped[..4], &[1, 2, 3, 255]);
    assert_eq!(
        screenshot_bounds(&monitors, &monitors[1], 4, 3),
        Some(RectI::new(0, 0, 2, 2))
    );
    assert!(screenshot_bounds(&monitors, &monitors[0], 2, 2).is_none());
    assert!(screenshot_bounds(&monitors[..1], &monitors[1], 2, 2).is_none());
    assert!(crop_rgba_to_monitor(&image, 4, 3, monitors[1].bounds_phys).is_none());
    assert!(crop_rgba_to_monitor(&image[..32], 4, 3, bounds).is_none());
}

#[test]
fn converts_8bit_formats_with_padded_stride_and_y_invert() {
    // 2x2 image, stride 12 (4 bytes padding per row).
    // Row 0: pixel(0,0)=(B=1,G=2,R=3,A=0), pixel(1,0)=(4,5,6,0)
    // Row 1: pixel(0,1)=(7,8,9,0),         pixel(1,1)=(10,11,12,0)
    let src = vec![
        1, 2, 3, 0, 4, 5, 6, 0, 0xAA, 0xBB, 0xCC, 0xDD, // row 0 + pad
        7, 8, 9, 0, 10, 11, 12, 0, 0xEE, 0xFF, 0x11, 0x22, // row 1 + pad
    ];

    let (w, h, out) = convert_shm_to_bgra8(
        &src,
        2,
        2,
        12,
        wl_shm::Format::Xrgb8888,
        false,
        Transform::Normal,
    )
    .unwrap();
    assert_eq!((w, h), (2, 2));
    assert_eq!(&out[0..4], &[1, 2, 3, 0xFF]);
    assert_eq!(&out[12..16], &[10, 11, 12, 0xFF]);

    let (_, _, flipped) = convert_shm_to_bgra8(
        &src,
        2,
        2,
        12,
        wl_shm::Format::Xbgr8888,
        true,
        Transform::Normal,
    )
    .unwrap();
    // Top-left after Y invert is source row 1 col 0, R/B swapped.
    assert_eq!(&flipped[0..4], &[9, 8, 7, 0xFF]);
    // Bottom-right is source row 0 col 1, R/B swapped.
    assert_eq!(&flipped[12..16], &[6, 5, 4, 0xFF]);
}

#[test]
fn converts_10bit_formats_and_90deg_rotation() {
    // Xrgb2101010: R=1023, G=512, B=0 -> [0, 128, 255, 255]
    let px_xrgb: u32 = (1023 << 20) | (512 << 10);
    // Xbgr2101010: B=1023, G=0, R=255 -> [255, 0, 64, 255]
    let px_xbgr: u32 = (1023 << 20) | 255;

    let (_, _, out_r) = convert_shm_to_bgra8(
        &px_xrgb.to_le_bytes(),
        1,
        1,
        4,
        wl_shm::Format::Xrgb2101010,
        false,
        Transform::Normal,
    )
    .unwrap();
    assert_eq!(out_r, vec![0, 128, 255, 255]);

    let (_, _, out_b) = convert_shm_to_bgra8(
        &px_xbgr.to_le_bytes(),
        1,
        1,
        4,
        wl_shm::Format::Xbgr2101010,
        false,
        Transform::Normal,
    )
    .unwrap();
    assert_eq!(out_b, vec![255, 0, 64, 255]);

    // The compositor has already rotated the buffer counter-clockwise.
    let src = vec![10, 20, 30, 0, 40, 50, 60, 0];
    let (w, h, rot) = convert_shm_to_bgra8(
        &src,
        2,
        1,
        8,
        wl_shm::Format::Argb8888,
        false,
        Transform::_90,
    )
    .unwrap();
    assert_eq!((w, h), (1, 2));
    assert_eq!(&rot[0..4], &[10, 20, 30, 255]);
    assert_eq!(&rot[4..8], &[40, 50, 60, 255]);
}

#[test]
fn recovers_upright_opaque_pixels_from_each_wayland_transform() {
    // Original rows ABC / DEF. A flip mirrors left to right before rotation.
    for (transform, width, transformed) in [
        (Transform::Normal, 3, b"ABCDEF"),
        (Transform::_90, 2, b"CFBEAD"),
        (Transform::_180, 3, b"FEDCBA"),
        (Transform::_270, 2, b"DAEBFC"),
        (Transform::Flipped, 3, b"CBAFED"),
        (Transform::Flipped90, 2, b"ADBECF"),
        (Transform::Flipped180, 3, b"DEFABC"),
        (Transform::Flipped270, 2, b"FCEBDA"),
    ] {
        let raw: Vec<u8> = transformed.iter().flat_map(|&b| [b, 1, 2, 0]).collect();
        let (w, h, pixels) = convert_shm_to_bgra8(
            &raw,
            width,
            6 / width,
            width as usize * 4,
            wl_shm::Format::Xrgb8888,
            false,
            transform,
        )
        .unwrap();
        assert_eq!((w, h), (3, 2));
        let expected: Vec<u8> = b"ABCDEF".iter().flat_map(|&b| [b, 1, 2, 255]).collect();
        assert_eq!(pixels, expected, "{transform:?}");
    }
}

#[test]
fn dmabuf_fence_wait_is_bounded() {
    use std::os::unix::net::UnixStream;
    let (reader, _writer) = UnixStream::pair().unwrap();
    assert!(wait_dmabuf(-1, Instant::now()).is_err());
    assert!(
        wait_dmabuf(
            reader.as_raw_fd(),
            Instant::now() + Duration::from_millis(5)
        )
        .is_err()
    );
}

#[test]
fn dma_mapping_requires_in_bounds_storage_and_successful_sync() {
    let slot = ShmSlot::new(4096).unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let read = |offset, len| {
        read_dmabuf::<()>(slot.fd.as_raw_fd(), offset, len, deadline, |_| {
            panic!("must not read a memfd as DMA-BUF")
        })
    };
    assert!(read(4096, 4).unwrap_err().contains("exceeds allocation"));
    assert!(read(0, 4).unwrap_err().contains("DMA-BUF sync"));
}

#[test]
fn capture_reader_bounds_a_silent_or_oversized_stream() {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    let (reader, mut writer) = UnixStream::pair().unwrap();
    writer.write_all(b"1234").unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    assert_eq!(
        read_limited(&reader, 3, deadline).unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    assert_eq!(
        read_limited(&reader, 4, Instant::now() + Duration::from_millis(5))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::TimedOut
    );
}

#[test]
fn crops_vertically_stacked_equal_width_portal_screenshot() {
    // Two 2x2 monitors stacked vertically => 2x4 combined RGBA image.
    let mut img = vec![0u8; 2 * 4 * 4];
    // Bottom monitor starts at row 2: fill first pixel with red.
    let bottom_px = (2 * 2) * 4;
    img[bottom_px..bottom_px + 4].copy_from_slice(&[200, 10, 20, 255]);
    let (w, h, cropped) =
        crop_rgba_to_monitor(&img, 2, 4, iris_core::geometry::RectI::new(0, 2, 2, 2)).unwrap();
    assert_eq!((w, h), (2, 2));
    assert_eq!(&cropped[0..4], &[200, 10, 20, 255]);

    // Exact-size image does not crop.
    assert!(
        crop_rgba_to_monitor(&img, 2, 4, iris_core::geometry::RectI::new(0, 0, 2, 4)).is_none()
    );
}

#[test]
fn hdr_output_alone_does_not_make_a_capture_pq_or_linear() {
    let mut monitor = test_monitor(2, RectI::new(0, 0, 1, 1), 1.0);
    monitor.hdr = Some(iris_core::frame::HdrDisplayInfo {
        max_nits: 456.0,
        max_full_frame_nits: 456.0,
        min_nits: 0.005,
        sdr_white_nits: 140.0,
        unit_nits: 80.0,
        capture_encoding: HdrCaptureEncoding::Unspecified,
    });
    assert_ne!(
        requested_encoding(&monitor),
        Some(HdrCaptureEncoding::PqBt2020)
    );
    assert_ne!(
        requested_encoding(&monitor),
        Some(HdrCaptureEncoding::LinearSrgb)
    );
    let frame = bgra_frame(vec![1, 2, 3, 255], 1, 1, &monitor);
    assert_eq!(frame.format, FrameFormat::Bgra8Srgb);
    assert_eq!(frame.color_state, ColorState::SDR);
    assert_eq!(frame.monitor.hdr, monitor.hdr);
}

#[test]
fn plasma_keeps_cpu_and_gpu_on_screencast_for_hdr_outputs() {
    for (shared, hdr_output) in [(true, true), (true, false), (false, true)] {
        assert_eq!(
            kwin_route(true, shared, hdr_output),
            KwinCapture::AfterScreenCast
        );
        assert_eq!(kwin_route(false, shared, hdr_output), KwinCapture::Disabled);
    }
    assert_eq!(kwin_route(true, false, false), KwinCapture::BeforePortal);
    assert_eq!(kwin_route(false, false, false), KwinCapture::Disabled);
}

#[test]
fn normalizes_kwin_qimage_in_place() {
    // BGRA with padded stride 16 for a 2-pixel row.
    let mut raw = vec![0u8; 32];
    raw[0..8].copy_from_slice(&[10, 20, 30, 0, 40, 50, 60, 1]);
    raw[16..24].copy_from_slice(&[70, 80, 90, 2, 100, 110, 120, 3]);
    let out = qimage_to_bgra8(raw, 2, 2, 16, 4).unwrap();
    assert_eq!(
        out,
        vec![
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255
        ]
    );

    // RGBA is swapped in place without changing compact rows.
    let rgba = vec![30, 20, 10, 0, 60, 50, 40, 1];
    for format in [16, 17, 18] {
        let out = qimage_to_bgra8(rgba.clone(), 2, 1, 8, format).unwrap();
        assert_eq!(out, vec![10, 20, 30, 255, 40, 50, 60, 255]);
    }

    assert!(qimage_to_bgra8(vec![0u8; 7], 2, 1, 8, 4).is_err());
    assert!(qimage_to_bgra8(vec![0u8; 8], 2, 1, 8, 99).is_err());
}

#[test]
fn run_command_bounded_kills_timed_out_child() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "sleep 5"]);
    let err = run_command_bounded(&mut cmd, Duration::from_millis(80), 1024).unwrap_err();
    assert!(err.contains("timed out"), "unexpected error: {err}");
}
