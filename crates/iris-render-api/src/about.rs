//! Shared content of the about window.
//!
//! Both renderer backends take egui input through their own `egui_winit::State`
//! and call this UI, so the window exists once and stays backend-neutral.

use std::time::Duration;

use egui::{Align, Color32, Context, Layout, RichText, TextureHandle, TextureOptions, Ui};
use iris_core::pin::decode_image_bytes;
use iris_update::{UpdateStatus, UpdateStore};

use crate::simple_window::SimpleUi;

/// Logical size of the about window.
pub const ABOUT_WINDOW_SIZE: (u32, u32) = (440, 400);

const APP_NAME: &str = "IrisPick";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const AUTHOR: &str = "Ryan Wu";
const GITHUB_URL: &str = "https://github.com/ryans233/IrisPick";
const GITHUB_LABEL: &str = "github.com/ryans233/IrisPick";

const APP_ICON_PNG: &[u8] = include_bytes!("../../../apps/irispick/assets/IrisPick-1024.png");
const ICON_SIZE: f32 = 104.0;

const BG: Color32 = Color32::from_rgb(21, 21, 24);
const CARD: Color32 = Color32::from_rgb(29, 29, 34);
const CARD_BORDER: Color32 = Color32::from_rgb(46, 46, 54);
const BUTTON_BG: Color32 = Color32::from_rgb(34, 35, 43);
const TEXT: Color32 = Color32::from_rgb(230, 230, 236);
const MUTED: Color32 = Color32::from_rgb(145, 145, 156);
const ACCENT: Color32 = Color32::from_rgb(124, 140, 248);

/// App-provided hooks for the About window's update check. The app owns the
/// background check; the UI only renders the shared state and starts a check
/// when the user clicks **Check for updates**.
pub struct AboutUpdate {
    pub state: UpdateStore,
    pub check: Box<dyn FnMut()>,
}

/// About window content, shared by both renderers.
#[derive(Default)]
pub struct AboutUi {
    icon: Option<TextureHandle>,
    update: Option<AboutUpdate>,
}

impl AboutUi {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wire the update check and append a release link next to the version
    /// when a newer build is available.
    pub fn with_update(mut self, update: AboutUpdate) -> Self {
        self.update = Some(update);
        self
    }

    fn icon_texture(&mut self, ctx: &Context) -> Option<TextureHandle> {
        if self.icon.is_none() {
            match decode_image_bytes(APP_ICON_PNG) {
                Ok(image) => {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [image.width as usize, image.height as usize],
                        &image.rgba,
                    );
                    self.icon =
                        Some(ctx.load_texture("about-app-icon", image, TextureOptions::LINEAR));
                }
                Err(err) => log::warn!("about: decode app icon: {err}"),
            }
        }
        self.icon.clone()
    }
}

impl SimpleUi for AboutUi {
    fn show(&mut self, ctx: &Context, raw: egui::RawInput) -> (egui::FullOutput, bool) {
        let icon = self.icon_texture(ctx);
        let mut close = false;
        let update = &mut self.update;
        let status = update.as_ref().map(|update| update.state.status());
        let checking = matches!(status.as_ref(), Some(UpdateStatus::Checking));
        let output = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(BG)
                        .inner_margin(egui::Margin::same(22)),
                )
                .show(ui, |ui| {
                    let status = status.clone();
                    let status_text = status.as_ref().map(update_status_text);
                    if checking {
                        ui.ctx().request_repaint_after(Duration::from_millis(100));
                    }
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                        if let Some(icon) = &icon {
                            ui.add(
                                egui::Image::new((icon.id(), icon.size_vec2()))
                                    .fit_to_exact_size(egui::vec2(ICON_SIZE, ICON_SIZE)),
                            );
                        }
                        ui.add_space(10.0);
                        ui.label(RichText::new(APP_NAME).size(24.0).strong().color(TEXT));
                        ui.add_space(2.0);
                        let version_text =
                            iris_i18n::tf("Version {version}", &[("version", APP_VERSION)]);
                        let font = egui::FontId::proportional(12.0);
                        let version_width = ui
                            .painter()
                            .layout_no_wrap(version_text.clone(), font.clone(), MUTED)
                            .size()
                            .x;
                        let status_width = status_text.as_ref().map_or(0.0, |text| {
                            ui.painter()
                                .layout_no_wrap(text.clone(), font.clone(), ACCENT)
                                .size()
                                .x
                        });
                        let spacing = if status_text.is_some() {
                            ui.spacing().item_spacing.x
                        } else {
                            0.0
                        };
                        let row_width = version_width + spacing + status_width;
                        ui.allocate_ui_with_layout(
                            egui::vec2(row_width, 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.label(RichText::new(version_text).size(12.0).color(MUTED));
                                if let (Some(status), Some(status_text)) = (status, status_text) {
                                    match &status {
                                        UpdateStatus::Idle | UpdateStatus::Failed { .. } => {
                                            let response = ui.link(
                                                RichText::new(status_text).size(12.0).color(ACCENT),
                                            );
                                            let response = match &status {
                                                UpdateStatus::Failed { message } => {
                                                    response.on_hover_text(message.as_str())
                                                }
                                                _ => response,
                                            };
                                            if response.clicked() {
                                                if let Some(update) = update.as_mut() {
                                                    (update.check)();
                                                }
                                                ui.ctx().request_repaint();
                                            }
                                        }
                                        UpdateStatus::Checking | UpdateStatus::UpToDate { .. } => {
                                            ui.label(
                                                RichText::new(status_text).size(12.0).color(MUTED),
                                            );
                                        }
                                        UpdateStatus::Available { version, url, .. } => {
                                            ui.hyperlink_to(
                                                RichText::new(status_text).size(12.0).color(ACCENT),
                                                url.as_str(),
                                            )
                                            .on_hover_text(format!(
                                                "{} · v{version}",
                                                iris_i18n::t("View GitHub release")
                                            ));
                                        }
                                    }
                                }
                            },
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(iris_i18n::t(
                                "Windows / macOS / Linux · Local OCR · HDR screenshot",
                            ))
                            .size(11.0)
                            .color(MUTED),
                        );
                    });

                    ui.add_space(18.0);
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(egui::Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 8.0;
                            info_row(ui, "GitHub", |ui| {
                                ui.hyperlink_to(
                                    RichText::new(GITHUB_LABEL).size(13.0).color(ACCENT),
                                    GITHUB_URL,
                                )
                                .on_hover_text(GITHUB_URL);
                            });
                            info_row(ui, iris_i18n::t("Author"), |ui| {
                                ui.label(RichText::new(AUTHOR).size(13.0).color(TEXT));
                            });
                        });

                    ui.add_space(18.0);
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                        let button = egui::Button::new(
                            RichText::new(iris_i18n::t("Close")).size(13.0).color(TEXT),
                        )
                        .fill(BUTTON_BG)
                        .stroke(egui::Stroke::new(1.0, CARD_BORDER))
                        .corner_radius(8)
                        .min_size(egui::vec2(96.0, 32.0));
                        if ui.add(button).clicked() {
                            close = true;
                        }
                    });
                });
        });
        (output, close)
    }
}

fn update_status_text(status: &UpdateStatus) -> String {
    match status {
        UpdateStatus::Idle => iris_i18n::t("Check for updates").to_string(),
        UpdateStatus::Checking => iris_i18n::t("Checking for updates…").to_string(),
        UpdateStatus::UpToDate { latest, .. } => {
            iris_i18n::tf("Up to date (v{version})", &[("version", latest)])
        }
        UpdateStatus::Available { .. } => iris_i18n::t("New version available").to_string(),
        UpdateStatus::Failed { .. } => iris_i18n::t("Update check failed").to_string(),
    }
}

fn info_row(ui: &mut Ui, label: &str, value: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [78.0, 22.0],
            egui::Label::new(RichText::new(label).size(12.0).color(MUTED)),
        );
        value(ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(status: UpdateStatus) -> Vec<(String, egui::Rect)> {
        let store = UpdateStore::new();
        store.set(status);
        let mut ui = AboutUi::new().with_update(AboutUpdate {
            state: store,
            check: Box::new(|| {}),
        });
        let ctx = egui::Context::default();
        let screen = egui::vec2(ABOUT_WINDOW_SIZE.0 as f32, ABOUT_WINDOW_SIZE.1 as f32);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            ..Default::default()
        };
        let (mut first, _) = ui.show(&ctx, raw.clone());
        first.textures_delta.clear();
        let (mut output, _) = ui.show(&ctx, raw);
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_string(),
                    shape.shape.visual_bounding_rect(),
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn about_status_uses_version_row_and_single_label() {
        let cases = [
            (UpdateStatus::Idle, "Check for updates"),
            (UpdateStatus::Checking, "Checking for updates…"),
            (
                UpdateStatus::Available {
                    current: APP_VERSION.into(),
                    version: "9.9.9".into(),
                    url: "https://example.test/release".into(),
                },
                "New version available",
            ),
            (
                UpdateStatus::UpToDate {
                    current: APP_VERSION.into(),
                    latest: "9.9.9".into(),
                },
                "Up to date (v9.9.9)",
            ),
            (
                UpdateStatus::Failed {
                    message: "offline".into(),
                },
                "Update check failed",
            ),
        ];
        for (status, expected) in cases {
            let text = render(status);
            let version_text = format!("Version {APP_VERSION}");
            let version = text
                .iter()
                .find(|(value, _)| value == &version_text)
                .expect("version row");
            let status_rows = text
                .iter()
                .filter(|(value, _)| {
                    matches!(
                        value.as_str(),
                        "Check for updates"
                            | "Checking for updates…"
                            | "New version available"
                            | "Update check failed"
                    ) || value.starts_with("Up to date (v")
                })
                .collect::<Vec<_>>();
            assert_eq!(
                status_rows.len(),
                1,
                "expected one update state label, got {status_rows:?}"
            );
            assert_eq!(status_rows[0].0, expected);
            assert!(
                (status_rows[0].1.center().y - version.1.center().y).abs() < 4.0,
                "status {expected} is not in the version row"
            );
            let bottom = text.iter().map(|(_, rect)| rect.max.y).fold(0.0, f32::max);
            assert!(
                bottom <= ABOUT_WINDOW_SIZE.1 as f32 - 16.0,
                "overflow: {bottom}"
            );
        }
    }
}
