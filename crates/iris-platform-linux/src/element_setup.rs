//! Interactive GNOME element-detection setup flow.
//!
//! The platform crate owns the dialog copy, user consent and preference
//! persistence; `iris-native` only selects this implementation for Linux.

use iris_config::RuntimeSettings;
use iris_platform::{ElementSetup, ElementSetupResult};

use crate::gnome_extension::GnomeSetupOutcome;

/// True when GNOME element detection needs an interactive install/enable step.
pub fn element_setup_required() -> bool {
    !crate::is_x11() && crate::gnome_extension::setup_required()
}

/// Ensure the GNOME helper extension is installed and enabled.
pub fn ensure_element_setup() -> ElementSetup {
    match crate::gnome_extension::ensure_gnome_extension() {
        GnomeSetupOutcome::NotGnome => ElementSetup::NotApplicable,
        GnomeSetupOutcome::Ready => ElementSetup::Ready,
        GnomeSetupOutcome::InstalledNeedsRelogin => ElementSetup::NeedsRestart,
        GnomeSetupOutcome::Declined(reason) => ElementSetup::Declined(reason),
    }
}

fn show_info_dialog(title: &str, description: &str) {
    let _ = rfd::MessageDialog::new()
        .set_title(title)
        .set_description(description)
        .set_level(rfd::MessageLevel::Info)
        .show();
}

/// Ask whether to install/enable the GNOME helper extension and persist an
/// explicit refusal. Returns [`ElementSetupResult::DisabledPreference`] when
/// the user chose No so callers can close a settings window.
pub fn configure_element_detection(runtime: &mut RuntimeSettings) -> ElementSetupResult {
    if !runtime.linux_elements || !element_setup_required() {
        return ElementSetupResult::Unchanged;
    }
    let answer = rfd::MessageDialog::new()
        .set_title(iris_i18n::t("Install GNOME Shell extension?"))
        .set_description(iris_i18n::t(
            "Element detection on GNOME requires the IrisPick Shell extension, which is not installed or not enabled. Install and enable it now in your user's extension directory? Choose No to disable element detection; you can re-enable it later in Settings → Advanced → Element Detection.",
        ))
        .set_buttons(rfd::MessageButtons::YesNoCancel)
        .show();
    match answer {
        rfd::MessageDialogResult::No => {
            runtime.linux_elements = false;
            if let Err(err) = iris_config::settings_file::update_runtime_preference(|runtime| {
                runtime.linux_elements = false;
            }) {
                log::warn!("persist disabled Linux element detection: {err}");
                show_info_dialog(iris_i18n::t("IrisPick"), &err);
            }
            return ElementSetupResult::DisabledPreference;
        }
        rfd::MessageDialogResult::Yes => {}
        _ => {
            log::warn!("GNOME extension confirmation dismissed or unavailable");
            return ElementSetupResult::Unchanged;
        }
    }
    match ensure_element_setup() {
        ElementSetup::NotApplicable | ElementSetup::Ready => {}
        ElementSetup::NeedsRestart => show_info_dialog(
            iris_i18n::t("IrisPick"),
            iris_i18n::t(
                "The IrisPick GNOME Shell extension was installed and enabled. Log out and log back in once to activate it; element detection will work after the next login.",
            ),
        ),
        ElementSetup::Declined(reason) => {
            log::warn!("GNOME extension setup declined or failed: {reason}");
            show_info_dialog(
                iris_i18n::t("IrisPick"),
                &iris_i18n::tf("GNOME Shell extension error: {err}", &[("err", &reason)]),
            );
        }
    }
    ElementSetupResult::Unchanged
}
