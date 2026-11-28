use super::{Settings, i18n};
use eframe::egui;

impl Settings {
    pub(super) fn plugins_tab(&mut self, ui: &mut egui::Ui) {
        let result = self.plugins.get_or_insert_with(|| {
            let text = crate::mickey::ask(&["plugins", "list"])?;
            serde_json::from_str(&text).map_err(|err| err.to_string())
        });
        let mut action = None;
        match result {
            Err(err) => {
                ui.label(err.as_str());
            }
            Ok(list) => {
                ui.label(i18n::t("plugins.directory"));
                ui.monospace(list["directory"].as_str().unwrap_or_default());
                for package in list["packages"].as_array().into_iter().flatten() {
                    let id = package["id"].as_str().unwrap_or_default();
                    if let Some(error) = package["error"].as_str() {
                        ui.label(format!("{id}: {error}"));
                        continue;
                    }
                    let name = package["name"].as_str().unwrap_or(id);
                    let version = package["version"].as_str().unwrap_or_default();
                    let mut enabled = package["enabled"].as_bool().unwrap_or(false);
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(&mut enabled, format!("{name} {version}"))
                            .changed()
                        {
                            action =
                                Some((if enabled { "enable" } else { "disable" }, id.to_string()));
                        }
                        if package["settings"] == true
                            && ui.button(i18n::t("plugins.configure")).clicked()
                        {
                            action = Some(("settings", id.to_string()));
                        }
                    });
                }
            }
        }
        if let Some((verb, id)) = action {
            self.message = crate::mickey::ask(&["plugins", verb, &id])
                .err()
                .unwrap_or_default();
            self.plugins = None;
        }
        if ui.button(i18n::t("plugins.refresh")).clicked() {
            self.plugins = None;
        }
    }
}
