//! Shared lifetime handling for desktop portal sessions.

use ashpd::desktop::{Session, SessionPortal};
use zbus::proxy::{CacheProperties, SignalStream};
use zbus::zvariant::{LE, OwnedObjectPath, serialized::Context, to_bytes};

/// ashpd exposes the session handle through its D-Bus object path encoding.
pub(crate) fn session_path(
    session: &Session<'_, impl SessionPortal>,
) -> zbus::Result<OwnedObjectPath> {
    let data = to_bytes(Context::new_dbus(LE, 0), session)?;
    let (path, _) = data.deserialize::<OwnedObjectPath>()?;
    Ok(path)
}

/// Listen to this session's Closed signal without constraining its body.
/// Portals can send an empty signal or a dictionary of closure details.
pub(crate) async fn session_closed(
    portal: &zbus::Proxy<'_>,
    session: &Session<'_, impl SessionPortal>,
) -> zbus::Result<SignalStream<'static>> {
    // Preserve the original connection and destination so a different portal
    // cannot close this session.
    let proxy: zbus::Proxy = zbus::proxy::Builder::new(portal.connection())
        .destination(portal.destination().to_owned())?
        .path(session_path(session)?)?
        .interface("org.freedesktop.portal.Session")?
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    proxy.receive_signal("Closed").await
}
