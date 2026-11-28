//! The monitor-input extension has a separate window and settings lifecycle.
use crate::settings::{self, INPUTS, Settings};
use eframe::egui;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

type Choices = Vec<(String, String)>; // stored identifier and visible label

struct Devices {
    own: String,
    pcs: Choices,
    monitors: Choices,
    warnings: Vec<String>,
}

impl Devices {
    fn scan() -> Self {
        let mut warnings = Vec::new();
        let mut pcs: Choices = crate::ask(&["peers", "--keys"])
            .and_then(|s| {
                serde_json::from_str::<Choices>(&s)
                    .map_err(|e| format!("Reading Mickey peers: {e}"))
            })
            .unwrap_or_else(|err| {
                warnings.push(err);
                Vec::new()
            })
            .into_iter()
            .map(|(name, key)| (key, name))
            .collect();
        let monitors = crate::display::choices().unwrap_or_else(|err| {
            warnings.push(err);
            Vec::new()
        });
        let own = crate::ask(&["id", "--key"]).unwrap_or_else(|err| {
            warnings.push(format!("Could not identify this PC: {err}"));
            String::new()
        });
        if !own.is_empty() {
            let name = mickey_config::Config::load()
                .ok()
                .flatten()
                .unwrap_or_else(mickey_config::Config::empty)
                .this_pc
                .name();
            pcs.insert(0, (own.clone(), format!("{name} (this PC)")));
        }
        Self {
            own,
            pcs,
            monitors: monitors
                .into_iter()
                .map(|(id, label)| (id.clone(), format!("{id}  {label}")))
                .collect(),
            warnings,
        }
    }
}

impl Devices {
    fn fill_unambiguous(&self, form: &mut Settings) {
        if form.controller.is_empty() {
            form.controller.clone_from(&self.own);
        }
        if form.other_pc.is_empty() {
            let mut others = self.pcs.iter().filter(|(key, _)| key != &form.controller);
            if let (Some((key, _)), None) = (others.next(), others.next()) {
                form.other_pc.clone_from(key);
            }
        }
        if form.monitor.is_empty()
            && let [(id, _)] = self.monitors.as_slice()
        {
            form.monitor.clone_from(id);
        }
    }

    fn missing(&self, form: &Settings) -> Option<&'static str> {
        if self.own.is_empty() {
            Some("Refresh devices to identify this PC.")
        } else if form.controller != self.own {
            Some("Configure the monitor on the selected controller PC.")
        } else if !self.pcs.iter().any(|(key, _)| key != &self.own) {
            Some(
                "No paired peer is listed yet. Connect the other PC in Mickey, then refresh devices.",
            )
        } else if form.other_pc == self.own
            || !self.pcs.iter().any(|(key, _)| key == &form.other_pc)
        {
            Some("Select the paired computer under Other PC.")
        } else if self.monitors.is_empty() {
            Some(
                "No monitors were detected. Check the display connection on this PC, then refresh devices.",
            )
        } else if !self.monitors.iter().any(|(id, _)| id == &form.monitor) {
            Some("Select the shared monitor under Monitor on this PC.")
        } else if form.controller_input == form.other_input {
            Some("Choose a different monitor input for each PC.")
        } else {
            None
        }
    }
}

fn scan() -> Receiver<Devices> {
    let (send, recv) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(Devices::scan());
    });
    recv
}

struct Editor {
    settings: Settings,
    devices: Option<Devices>,
    scanning: Option<Receiver<Devices>>,
    notice: String,
}

impl Editor {
    fn load() -> Self {
        let (saved, notice) = match settings::load() {
            Ok(saved) => (saved, String::new()),
            Err(err) => (None, format!("Could not read saved settings: {err}")),
        };
        Self {
            settings: saved.unwrap_or_else(|| Settings {
                controller_input: "HDMI-1".into(),
                other_input: "DP".into(),
                ..Default::default()
            }),
            devices: None,
            scanning: Some(scan()),
            notice,
        }
    }
}

fn choose(ui: &mut egui::Ui, label: &str, value: &mut String, choices: &Choices) {
    ui.label(label);
    let current = choices
        .iter()
        .find(|(id, _)| id == value)
        .map(|(_, label)| label.as_str())
        .unwrap_or(if value.is_empty() {
            "Select…"
        } else {
            value.as_str()
        });
    egui::ComboBox::from_id_salt(label)
        .selected_text(current)
        .width(280.0)
        .show_ui(ui, |ui| {
            for (id, name) in choices {
                ui.selectable_value(value, id.clone(), name);
            }
        });
    ui.end_row();
}

impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if let Some(pending) = &self.scanning {
            if let Ok(devices) = pending.try_recv() {
                devices.fill_unambiguous(&mut self.settings);
                self.devices = Some(devices);
                self.scanning = None;
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Monitor input");
            ui.separator();
            if let Some(devices) = &self.devices {
                let form = &mut self.settings;
                let inputs: Choices = INPUTS
                    .iter()
                    .map(|(_, s)| (s.to_string(), s.to_string()))
                    .collect();

                    egui::Grid::new("monitor-form")
                        .spacing([12.0, 9.0])
                        .show(ui, |ui| {
                            choose(ui, "Controller PC", &mut form.controller, &devices.pcs);
                            choose(ui, "Other PC", &mut form.other_pc, &devices.pcs);
                            choose(
                                ui,
                                "Monitor on this PC",
                                &mut form.monitor,
                                &devices.monitors,
                            );
                            choose(ui, "Controller input", &mut form.controller_input, &inputs);
                            choose(ui, "Other PC input", &mut form.other_input, &inputs);
                        });
                let missing = devices.missing(form);
                if let Some(reason) = missing {
                    ui.label(reason);
                }
                for warning in &devices.warnings {
                    ui.label(warning);
                }
                let valid = missing.is_none();
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.add_enabled(valid, egui::Button::new("Apply")).clicked() {
                        self.notice = match settings::save(form) {
                            Ok(()) => {
                                "Saved. Enable Monitor input in Mickey’s Plugins tab to switch on handoff.".into()
                            }
                            Err(err) => format!("Could not save: {err}"),
                        };
                    }
                    if ui
                        .add_enabled(
                            self.scanning.is_none(),
                            egui::Button::new("Refresh devices"),
                        )
                        .clicked()
                    {
                        self.scanning = Some(scan());
                    }
                });
            }
            if self.scanning.is_some() {
                ui.label("Finding PCs and monitors…");
            }
            if !self.notice.is_empty() {
                ui.label(&self.notice);
            }
        });
    }
}

pub fn window() -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Mickey · Monitor input")
            .with_app_id("mickey-monitor-input-settings")
            .with_inner_size([590.0, 385.0]),
        ..Default::default()
    };
    match eframe::run_native(
        "mickey-monitor-input-settings",
        options,
        Box::new(|_| Ok(Box::new(Editor::load()))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("monitor-input: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_two_pc_one_monitor_setup_is_ready_and_multiple_monitors_need_a_choice() {
        let mut devices = Devices {
            own: "desktop".into(),
            pcs: vec![
                ("desktop".into(), "Desktop".into()),
                ("laptop".into(), "Laptop".into()),
            ],
            monitors: vec![("display1".into(), "MSI".into())],
            warnings: Vec::new(),
        };
        let mut form = Settings {
            controller_input: "HDMI-1".into(),
            other_input: "DP".into(),
            ..Default::default()
        };
        devices.fill_unambiguous(&mut form);
        assert_eq!(devices.missing(&form), None);
        assert_eq!(form.other_pc, "laptop");
        devices
            .monitors
            .push(("display2".into(), "Other monitor".into()));
        form.monitor.clear();
        devices.fill_unambiguous(&mut form);
        assert!(form.monitor.is_empty());
        assert!(
            devices
                .missing(&form)
                .unwrap()
                .contains("Select the shared monitor")
        );
    }
}
