use super::{Settings, i18n};
use eframe::egui;

use serde_json::Value;
use std::sync::mpsc::{self, Receiver, TryRecvError};

struct Reply {
    action_error: Option<String>,
    packages: Result<Value, String>,
}

#[derive(Default)]
pub(super) struct Plugins {
    packages: Option<Result<Value, String>>,
    pending: Option<Receiver<Reply>>,
}

impl Plugins {
    fn fetch(&mut self, ctx: egui::Context, action: Option<(&'static str, String)>) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let action_error =
                action.and_then(|(verb, id)| crate::mickey::query(&["plugins", verb, &id]).err());
            let packages = crate::mickey::query(&["plugins", "list"])
                .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()));
            let _ = tx.send(Reply {
                action_error,
                packages,
            });
            ctx.request_repaint();
        });
    }
}

impl Settings {
    pub(super) fn plugins_tab(&mut self, ui: &mut egui::Ui) {
        if let Some(rx) = &self.plugins.pending {
            match rx.try_recv() {
                Ok(reply) => {
                    self.plugins.packages = Some(reply.packages);
                    self.message = reply.action_error.unwrap_or_default();
                    self.plugins.pending = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.plugins.packages = Some(Err("Plugin query stopped".into()));
                    self.plugins.pending = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.plugins.packages.is_none() && self.plugins.pending.is_none() {
            self.plugins.fetch(ui.ctx().clone(), None);
        }
        let busy = self.plugins.pending.is_some();
        if busy {
            ui.spinner();
        }
        ui.add_enabled_ui(!busy, |ui| {
            let result = &self.plugins.packages;
            let mut action = None;
            match result {
                None => {}
                Some(Err(err)) => {
                    ui.label(err.as_str());
                }
                Some(Ok(list)) => {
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
                                action = Some((
                                    if enabled { "enable" } else { "disable" },
                                    id.to_string(),
                                ));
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
            if action.is_some() || ui.button(i18n::t("plugins.refresh")).clicked() {
                self.plugins.fetch(ui.ctx().clone(), action);
            }
        });
    }
}
