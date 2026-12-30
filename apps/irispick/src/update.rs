//! Background GitHub release check shared by the About window and startup.

use std::time::Duration;

use iris_update::{LATEST_RELEASE_API_URL, UpdateStatus, UpdateStore, release_status_from_json};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: u64 = 256 * 1024;

/// Fetch the latest stable GitHub release and compare it with this build.
fn check_latest() -> Result<UpdateStatus, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .into();
    let body = agent
        .get(LATEST_RELEASE_API_URL)
        .header(
            "User-Agent",
            concat!("IrisPick/", env!("CARGO_PKG_VERSION")),
        )
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|err| err.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .read_to_string()
        .map_err(|err| err.to_string())?;
    release_status_from_json(&body, env!("CARGO_PKG_VERSION"))
}

/// Start one check on a background thread and publish the result in `store`.
/// Does nothing when a check is already running. `on_done` runs on the worker
/// thread after the store has been updated.
pub(crate) fn spawn_check(store: UpdateStore, on_done: impl FnOnce(UpdateStatus) + Send + 'static) {
    if !store.begin_check() {
        return;
    }
    let worker_store = store.clone();
    let spawned = std::thread::Builder::new()
        .name("iris-update".into())
        .spawn(move || {
            let status = match check_latest() {
                Ok(status) => status,
                Err(message) => UpdateStatus::Failed { message },
            };
            log::debug!("update check: {status:?}");
            worker_store.set(status.clone());
            on_done(status);
        });
    if let Err(err) = spawned {
        log::warn!("update check thread: {err}");
        store.set(UpdateStatus::Failed {
            message: format!("Could not start update check: {err}"),
        });
    }
}
