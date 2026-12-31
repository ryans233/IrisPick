//! KWin can describe an HDR output with a Gamma 2.2 transfer function.
//! Match its explicit HDR switch to the Wayland connector in this snapshot.

use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop, event_created_child,
};

use super::State;
use crate::wayland::Registry;

mod protocol {
    use ::wayland_client;
    pub mod __interfaces {
        wayland_scanner::generate_interfaces!("src/display/kde-output-device-v2.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("src/display/kde-output-device-v2.xml");
}

use protocol::kde_output_device_mode_v2::KdeOutputDeviceModeV2;
use protocol::kde_output_device_registry_v2::{self, KdeOutputDeviceRegistryV2};
use protocol::kde_output_device_v2::{self, KdeOutputDeviceV2};

#[derive(Default)]
struct Output {
    name: Option<String>,
    enabled: bool,
    hdr: Option<bool>,
    done: bool,
}

#[derive(Default)]
pub(super) struct Outputs(std::collections::HashMap<wayland_client::backend::ObjectId, Output>);

impl Outputs {
    pub(super) fn hdr_enabled(&self, connector: Option<&str>) -> Option<bool> {
        match_connector(self.0.values(), connector?)
    }
}

fn match_connector<'a>(outputs: impl Iterator<Item = &'a Output>, name: &str) -> Option<bool> {
    let mut matches = outputs.filter(|o| o.done && o.enabled && o.name.as_deref() == Some(name));
    let hdr = matches.next()?.hdr?;
    matches.next().is_none().then_some(hdr)
}

pub(super) fn bind(globals: &Registry, qh: &QueueHandle<State>) {
    // Older protocol versions lack destructors for the mode objects.
    // Only bind on the short-lived connection owned by this enumeration.
    if crate::wayland::socket_session_id().is_some() {
        return;
    }
    if let Ok(registry) = globals.bind::<KdeOutputDeviceRegistryV2, _, _>(qh, 21..=21, ()) {
        registry.stop();
        return;
    }
    // Before the registry was introduced each output was its own global.
    for global in globals.list() {
        if global.interface == KdeOutputDeviceV2::interface().name && global.version >= 3 {
            globals
                .registry()
                .bind::<KdeOutputDeviceV2, _, _>(global.name, 3, qh, ());
        }
    }
}

impl Dispatch<KdeOutputDeviceRegistryV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &KdeOutputDeviceRegistryV2,
        _: kde_output_device_registry_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(State, KdeOutputDeviceRegistryV2, [
        kde_output_device_registry_v2::EVT_OUTPUT_OPCODE => (KdeOutputDeviceV2, ()),
    ]);
}

impl Dispatch<KdeOutputDeviceV2, ()> for State {
    fn event(
        state: &mut Self,
        device: &KdeOutputDeviceV2,
        event: kde_output_device_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use kde_output_device_v2::Event;
        let output = state.kwin.0.entry(device.id()).or_default();
        match event {
            Event::Name { name } => output.name = Some(name),
            Event::Enabled { enabled } => output.enabled = enabled == 1,
            Event::HighDynamicRange { hdr_enabled } => output.hdr = Some(hdr_enabled == 1),
            Event::Done => {
                output.done = true;
                return;
            }
            Event::Removed => {
                state.kwin.0.remove(&device.id());
                return;
            }
            _ => return,
        }
        output.done = false;
    }

    event_created_child!(State, KdeOutputDeviceV2, [
        kde_output_device_v2::EVT_MODE_OPCODE => (KdeOutputDeviceModeV2, ()),
    ]);
}

delegate_noop!(State: ignore KdeOutputDeviceModeV2);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_enabled_outputs_match_by_unique_name() {
        let output = |name: &str, hdr| Output {
            name: Some(name.to_owned()),
            enabled: true,
            hdr: Some(hdr),
            done: true,
        };
        let mut outputs = [output("DP-1", false), output("DP-2", true)];
        assert_eq!(match_connector(outputs.iter(), "DP-1"), Some(false));
        assert_eq!(match_connector(outputs.iter(), "DP-2"), Some(true));
        assert_eq!(match_connector(outputs.iter(), "DP-3"), None);
        outputs[0] = output("DP-2", false);
        assert_eq!(match_connector(outputs.iter(), "DP-2"), None);
        outputs[0].enabled = false;
        assert_eq!(match_connector(outputs.iter(), "DP-2"), Some(true));
        outputs[1].done = false;
        assert_eq!(match_connector(outputs.iter(), "DP-2"), None);
    }
}
