//! KWin (KDE Plasma) D-Bus scripting bridge: state queries and pin scripts.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use iris_core::frame::MonitorInfo;
use iris_core::geometry::RectF;
use serde_json::Value;

use super::PIN_APP_ID;

static KWIN_SCRIPT_SEQ: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// KWin (KDE Plasma) D-Bus scripting bridge
// ---------------------------------------------------------------------------

struct KWinBridge {
    tx: Mutex<Option<std::sync::mpsc::SyncSender<String>>>,
}

#[zbus::interface(name = "io.github.irispick.KWinBridge")]
impl KWinBridge {
    #[zbus(name = "report")]
    fn report(&self, payload: String) {
        if let Ok(mut guard) = self.tx.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(payload);
        }
    }
}

pub(crate) struct KWinSnapshot {
    pub cursor_logical: Option<(f64, f64)>,
    pub windows: Vec<KWinWindow>,
}

pub(crate) struct KWinWindow {
    pub id: u64,
    pub(super) frame: [f64; 4],
    client: [f64; 4],
    buffer: Option<[f64; 4]>,
    pub class: String,
    pub title: String,
    pub pid: u64,
}

pub(super) fn run_kwin_script(script_body: &str) -> Option<String> {
    let seq = KWIN_SCRIPT_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let plugin_name = format!("irispick_helper_{pid}_{seq}");
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let script_path = runtime_dir.join(format!("{plugin_name}.js"));

    let (tx, rx) = std::sync::mpsc::sync_channel::<String>(1);
    let script_path_str = script_path.to_string_lossy().to_string();

    futures_lite::future::block_on(async {
        let conn = zbus::connection::Builder::session()
            .ok()?
            .serve_at(
                "/IrisPickKWinHelper",
                KWinBridge {
                    tx: Mutex::new(Some(tx)),
                },
            )
            .ok()?
            .build()
            .await
            .ok()?;
        let bus_name = conn.unique_name()?.to_string();
        let js = script_body.replace("__IRISPICK_BUS__", &bus_name);
        std::fs::write(&script_path, js).ok()?;

        let scripting = zbus::Proxy::new(
            &conn,
            "org.kde.KWin",
            "/Scripting",
            "org.kde.kwin.Scripting",
        )
        .await
        .ok()?;
        let id: i32 = scripting
            .call(
                "loadScript",
                &(script_path_str.as_str(), plugin_name.as_str()),
            )
            .await
            .ok()?;
        if id < 0 {
            let _ = std::fs::remove_file(&script_path);
            return None;
        }
        let script_obj = format!("/Scripting/Script{id}");
        if let Ok(script_proxy) = zbus::Proxy::new(
            &conn,
            "org.kde.KWin",
            script_obj.as_str(),
            "org.kde.kwin.Script",
        )
        .await
        {
            let _: Result<(), _> = script_proxy.call("run", &()).await;
        }
        let out = rx.recv_timeout(Duration::from_millis(200)).ok();
        let _: Result<bool, _> = scripting
            .call("unloadScript", &(plugin_name.as_str(),))
            .await;
        let _ = std::fs::remove_file(&script_path);
        out
    })
}

const KWIN_QUERY_STATE: &str = r#"
(function() {
  // Qt exposes these lists as indexed sequences, including desktops and activities.
  function includesCurrent(values, current) {
    return !values || !values.length || !current ||
      Array.prototype.indexOf.call(values, current) !== -1;
  }
  // KWin stacks bottom to top. windowList() can retain creation order after a raise.
  var list = workspace.stackingOrder;
  if (!list || typeof list.length !== "number") {
    list = (typeof workspace.windowList === "function")
      ? workspace.windowList()
      : workspace.clientList();
  }
  var out = [];
  for (var i = list.length - 1; i >= 0; --i) {
    var w = list[i];
    if (!w || w.minimized || w.hidden || w.deleted || w.desktopWindow ||
        w.outline || w.dndIcon || w.opacity === 0) continue;
    if (!w.onAllDesktops) {
      if (!includesCurrent(w.desktops, workspace.currentDesktop)) continue;
      if (typeof w.desktop === "number" && typeof workspace.currentDesktop === "number" &&
          w.desktop !== -1 && w.desktop !== workspace.currentDesktop) continue;
    }
    if (!includesCurrent(w.activities, workspace.currentActivity)) continue;
    var g = w.frameGeometry;
    if (!g || g.width <= 1 || g.height <= 1) continue;
    var client = w.clientGeometry || g;
    var buffer = w.bufferGeometry;
    out.push({
      id: i + 1,
      cx: client.x, cy: client.y, cw: client.width, ch: client.height,
      bx: buffer && buffer.x, by: buffer && buffer.y,
      bw: buffer && buffer.width, bh: buffer && buffer.height,
      x: g.x, y: g.y, w: g.width, h: g.height,
      class: String(w.resourceClass || ""),
      title: String(w.captionNormal || w.caption || ""),
      pid: Number(w.pid || 0)
    });
  }
  var c = workspace.cursorPos;
  callDBus(
    "__IRISPICK_BUS__",
    "/IrisPickKWinHelper",
    "io.github.irispick.KWinBridge",
    "report",
    JSON.stringify({ cursor: c ? [c.x, c.y] : null, windows: out })
  );
})();
"#;

pub(crate) fn kwin_query_state() -> Option<KWinSnapshot> {
    let payload = run_kwin_script(KWIN_QUERY_STATE)?;
    parse_kwin_snapshot(&payload)
}

pub(crate) fn parse_kwin_snapshot(json: &str) -> Option<KWinSnapshot> {
    fn rect(item: &Value, [x, y, w, h]: [&str; 4]) -> Option<[f64; 4]> {
        let (width, height) = (item[w].as_f64()?, item[h].as_f64()?);
        (width > 0.0 && height > 0.0).then_some([
            item[x].as_f64()?,
            item[y].as_f64()?,
            width,
            height,
        ])
    }

    let val: Value = serde_json::from_str(json).ok()?;
    let cursor_logical = val
        .get("cursor")
        .and_then(Value::as_array)
        .filter(|arr| arr.len() >= 2)
        .and_then(|arr| Some((arr[0].as_f64()?, arr[1].as_f64()?)));
    let mut windows = Vec::new();
    if let Some(arr) = val.get("windows").and_then(Value::as_array) {
        for item in arr {
            let Some(frame) = rect(item, ["x", "y", "w", "h"]) else {
                continue;
            };
            windows.push(KWinWindow {
                id: item.get("id").and_then(Value::as_u64).unwrap_or(0),
                frame,
                client: rect(item, ["cx", "cy", "cw", "ch"]).unwrap_or(frame),
                buffer: rect(item, ["bx", "by", "bw", "bh"]),
                class: item
                    .get("class")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                title: item
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                pid: item.get("pid").and_then(Value::as_u64).unwrap_or(0),
            });
        }
    }
    Some(KWinSnapshot {
        cursor_logical,
        windows,
    })
}

pub(crate) fn kwin_window_entries(
    excluded: &[isize],
    monitors: &[MonitorInfo],
) -> Vec<crate::ui_detect::WindowEntry> {
    let Some(snap) = kwin_query_state() else {
        return Vec::new();
    };
    kwin_entries(snap, excluded, monitors)
}

fn kwin_entries(
    snap: KWinSnapshot,
    excluded: &[isize],
    monitors: &[MonitorInfo],
) -> Vec<crate::ui_detect::WindowEntry> {
    let mut entries = Vec::new();
    for w in snap.windows {
        if excluded.contains(&(w.id as isize))
            || crate::ui_detect::is_self_window(&w.class, &w.title)
        {
            continue;
        }
        for part in
            crate::ui_detect::window_parts_with_buffer(monitors, 1.0, w.frame, w.client, w.buffer)
        {
            entries.push(crate::ui_detect::WindowEntry {
                id: w.id,
                rect: part.rect,
                scale: part.scale,
                client_rect: part.client_rect,
                buffer_rect: part.buffer_rect,
                pid: w.pid as u32,
                process: if w.pid > 0 {
                    format!("pid:{}", w.pid)
                } else {
                    w.class.clone()
                },
                class: w.class.clone(),
                title: w.title.clone(),
            });
        }
    }
    entries
}

/// PID and app id identify the process's pins. Only the matching title may
/// receive a geometry or stacking update, even when several map together.
pub(super) fn kwin_pin_script(title: &str, target: Option<RectF>, topmost: bool) -> String {
    let self_pid = std::process::id();
    let caption = Value::String(title.to_owned());
    let app_id = PIN_APP_ID.to_ascii_lowercase();
    // KWin exposes a value type. Modifying its properties in place can leave
    // the window unmoved. Preserve subpixel positions on fractional outputs.
    let pos_js = target
        .map(|RectF { x, y, w, h }| {
            format!(
                r#"var frame = w.frameGeometry;
    var resize = {w} > 0 && {h} > 0 &&
        (Math.abs(frame.width - {w}) > 1 || Math.abs(frame.height - {h}) > 1);
    w.frameGeometry = {{ x: {x}, y: {y}, width: resize ? Math.round({w}) : frame.width,
                         height: resize ? Math.round({h}) : frame.height }};
    var actual = w.frameGeometry;
    if (Math.abs(actual.x - ({x})) > 0.5 || Math.abs(actual.y - ({y})) > 0.5) break;
    if (resize && (Math.abs(actual.width - {w}) > 1 || Math.abs(actual.height - {h}) > 1)) break;"#
            )
        })
        .unwrap_or_default();
    format!(
        r#"
(function() {{
  var list = (typeof workspace.windowList === "function")
    ? workspace.windowList()
    : workspace.clientList();
  var result = "pending";
  for (var i = 0; i < list.length; ++i) {{
    var w = list[i];
    if (!w || Number(w.pid || 0) !== {self_pid}) continue;
    if (String(w.resourceClass || "").toLowerCase() !== "{app_id}") continue;
    if (String(w.captionNormal || w.caption || "") !== {caption}) continue;
    w.skipTaskbar = true;
    w.noBorder = true;
    w.keepAbove = {topmost};
    {pos_js}
    result = w.keepAbove === {topmost} ? "applied" : "unavailable";
    break;
  }}
  callDBus("__IRISPICK_BUS__", "/IrisPickKWinHelper", "io.github.irispick.KWinBridge",
           "report", result);
}})();
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iris_core::geometry::RectI;

    #[test]
    fn parses_kwin_snapshot_and_scales_rect() {
        let json = r#"{"cursor":[100.5,200.0],"windows":[{"id":1,"x":10,"y":20,"w":800,"h":600,"class":"org.kde.konsole","title":"Konsole","pid":42}]}"#;
        let snap = parse_kwin_snapshot(json).unwrap();
        assert_eq!(snap.cursor_logical, Some((100.5, 200.0)));
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(snap.windows[0].class, "org.kde.konsole");
        assert_eq!(snap.windows[0].buffer, None);

        let monitors = vec![MonitorInfo {
            id: 0,
            device_name: "DP-1".into(),
            bounds_phys: RectI::new(0, 0, 3840, 2160),
            work_phys: RectI::new(0, 0, 3840, 2160),
            scale: 2.0,
            hdr: None,
            native_handle: 1,
            adapter_luid: 0,
        }];
        assert_eq!(
            kwin_entries(snap, &[], &monitors).first().map(|w| w.rect),
            Some(RectI::new(20, 40, 1600, 1200))
        );
    }

    #[test]
    fn kwin_hit_order_preserves_overlaps_and_unclipped_buffers() {
        let snap = parse_kwin_snapshot(
            r#"{"windows":[
                {"id":5,"x":0,"y":0,"w":200,"h":180,"class":"io.github.irispick.IrisPick.pin"},
                {"id":4,"x":0,"y":0,"w":200,"h":180},
                {"id":3,"x":-4.25,"y":16,"w":280,"h":200,
                  "cx":-3,"cy":36.5,"cw":274,"ch":176,
                  "bx":-20.25,"by":-1.5,"bw":313.5,"bh":234},
                {"id":2,"x":0,"y":0,"w":480,"h":320,"bx":0,"by":0,"bw":0,"bh":320},
                {"id":1,"x":0,"y":0,"w":200,"h":180,"bx":12}
            ]}"#,
        )
        .unwrap();
        let bounds = RectI::new(0, 0, 1920, 1200);
        let monitor = MonitorInfo {
            id: 0,
            device_name: "test-kwin".into(),
            bounds_phys: bounds,
            work_phys: bounds,
            scale: 1.5,
            hdr: None,
            native_handle: 1,
            adapter_luid: 0,
        };
        let entries = kwin_entries(snap, &[4], &[monitor]);
        assert_eq!(entries.iter().map(|w| w.id).collect::<Vec<_>>(), [3, 2, 1]);
        let top = entries.iter().find(|w| w.rect.contains(120, 120)).unwrap();
        assert_eq!(top.rect, RectI::new(0, 24, 414, 300));
        assert_eq!(top.client_rect, RectI::new(-5, 55, 412, 264));
        assert_eq!(top.buffer_rect, Some(RectI::new(-30, -2, 470, 351)));
        assert_eq!(entries[1].buffer_rect, None);
        assert_eq!(entries[2].buffer_rect, None);
    }

    #[test]
    fn kwin_scripts_call_the_exported_dbus_method() {
        use zbus::object_server::Interface;

        let mut xml = String::new();
        KWinBridge {
            tx: Mutex::new(None),
        }
        .introspect_to_writer(&mut xml, 0);
        assert!(xml.contains(r#"<method name="report">"#));
        for js in [KWIN_QUERY_STATE, &kwin_pin_script("Pin", None, true)] {
            assert!(js.contains(r#""report","#));
        }
    }

    #[test]
    fn kwin_only_moves_the_named_pin_and_confirms_stacking() {
        let script = kwin_pin_script("贴图 #2", Some(RectF::new(-85.5, 60.25, 180., 100.)), true);
        let caption = script.find(r#"!== "贴图 #2""#).unwrap();
        assert!(
            script
                .find("w.frameGeometry = { x: -85.5, y: 60.25")
                .unwrap()
                > caption
        );
        assert!(script.contains("width: resize ? Math.round(180) : frame.width"));
        assert!(script.contains("height: resize ? Math.round(100) : frame.height"));
        assert!(script.contains("Math.abs(actual.x - (-85.5))"));
        assert!(script.contains("Math.abs(actual.y - (60.25))"));
        assert!(script.contains("w.keepAbove === true"));
        let toggle = kwin_pin_script("Pin \"A\" #7", None, false);
        assert!(toggle.contains(r#"!== "Pin \"A\" #7""#));
        assert!(!toggle.contains("w.frameGeometry"));
        assert!(toggle.contains("w.keepAbove === false"));
    }
}
