use crate::settings::{self, INPUTS, Mapping, Setup};
use crate::sync::{self, Choices, Devices};
use eframe::egui;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

fn scan(cached: Option<Choices>, read_inputs: bool) -> Receiver<Result<Devices, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| {
            let own = crate::ask(&["id", "--key"])?;
            let (local, warning) = match cached
                .map(Ok)
                .unwrap_or_else(|| sync::inventory(read_inputs))
            {
                Ok(rows) => (rows, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            let mut devices = sync::scan(&own, &local)?;
            if let Some(warning) = warning {
                devices.warnings.push(warning)
            }
            Ok(devices)
        })();
        let _ = tx.send(result);
    });
    rx
}

fn choose(ui: &mut egui::Ui, id: &str, value: &mut String, choices: &Choices) -> bool {
    let current = choices
        .iter()
        .find(|(k, _)| k == value)
        .map(|(_, v)| v.as_str())
        .unwrap_or(if value.is_empty() {
            "Select…"
        } else {
            value.as_str()
        });
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(current)
        .width(245.0)
        .show_ui(ui, |ui| {
            for (k, label) in choices {
                changed |= ui.selectable_value(value, k.clone(), label).changed();
            }
        });
    changed
}

struct Editor {
    own_name: String,
    devices: Option<Devices>,
    scanning: Option<Receiver<Result<Devices, String>>>,
    next_scan: Instant,
    peer: String,
    base: Option<Setup>,
    draft: Option<Setup>,
    notice: String,
}

impl Editor {
    fn new() -> Self {
        let own_name = mickey_config::Config::load()
            .ok()
            .flatten()
            .unwrap_or_else(mickey_config::Config::empty)
            .this_pc
            .name();
        Self {
            own_name,
            devices: None,
            scanning: Some(scan(None, false)),
            next_scan: Instant::now(),
            peer: String::new(),
            base: None,
            draft: None,
            notice: String::new(),
        }
    }

    fn reload(&mut self) {
        if let Some(d) = &self.devices
            && !self.peer.is_empty()
        {
            match settings::load() {
                Ok(db) => {
                    let setup = db.get(&d.own, &self.peer);
                    self.base = Some(setup.clone());
                    self.draft = Some(setup);
                }
                Err(e) => self.notice = e,
            }
        }
    }

    fn poll(&mut self) {
        if let Some(result) = self.scanning.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(v) => Some(v),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                "Device discovery stopped. Refresh devices to retry.".into(),
            )),
        }) {
            self.scanning = None;
            self.next_scan = Instant::now() + Duration::from_secs(5);
            match result {
                Ok(d) => {
                    if self.peer.is_empty() {
                        // Prefer the previously configured pair over a newly discovered peer.
                        let saved = settings::load().ok().and_then(|db| {
                            d.peers
                                .iter()
                                .find(|(key, _)| db.get(&d.own, key).revision.0 > 0)
                                .map(|(key, _)| key.clone())
                        });
                        if let Some(key) =
                            saved.or_else(|| d.peers.first().map(|(key, _)| key.clone()))
                        {
                            self.peer = key
                        }
                    }
                    self.devices = Some(d);
                    if self.draft == self.base {
                        self.reload()
                    }
                }
                Err(e) => self.notice = e,
            }
        }
        if self.scanning.is_none() && Instant::now() >= self.next_scan {
            let local = self
                .devices
                .as_ref()
                .and_then(|d| d.monitors.get(&d.own))
                .cloned();
            self.scanning = Some(scan(local, false));
        }
    }

    fn form(&mut self, ui: &mut egui::Ui) {
        let Some(d) = &self.devices else {
            ui.label("Finding paired PCs and monitors…");
            return;
        };
        let dirty = self.base != self.draft;
        ui.horizontal(|ui| {
            ui.label("Paired PC");
            ui.add_enabled_ui(!dirty, |ui| {
                if choose(ui, "peer", &mut self.peer, &d.peers) {
                    self.draft = None;
                    self.base = None
                }
            });
        });
        if self.draft.is_none() {
            self.reload()
        }
        let d = self.devices.as_ref().unwrap();
        for warning in &d.warnings {
            ui.label(warning);
        }
        let Some(form) = self.draft.as_mut() else {
            ui.label("Pair another PC in Mickey to configure a shared display.");
            return;
        };
        let peer_name = d
            .peers
            .iter()
            .find(|(k, _)| k == &self.peer)
            .map_or("Paired PC", |(_, n)| n);
        let pc_names: Choices = form
            .pcs
            .iter()
            .map(|key| {
                (
                    key.clone(),
                    if key == &d.own {
                        format!("{} (this PC)", self.own_name)
                    } else {
                        peer_name.to_string()
                    },
                )
            })
            .collect();
        if !d.monitors.contains_key(&self.peer) {
            ui.label("Waiting for the peer’s KVM Switch plugin. Enable it on both PCs to discover monitors and sync changes.");
        } else if !dirty
            && form.revision.0 > 0
            && d.revisions.get(&self.peer) == Some(&form.revision)
        {
            ui.label("Setup saved on both PCs.");
        } else if form.revision.0 > 0 && !dirty {
            ui.label("Waiting for the peer to confirm this setup.");
        }
        let inputs: Choices = INPUTS
            .iter()
            .map(|(_, name)| (name.to_string(), name.to_string()))
            .collect();
        let mut remove = None;
        for (i, m) in form.monitors.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.strong(format!("Monitor {}", i + 1));
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i)
                    }
                });
                egui::Grid::new("ports").show(ui, |ui| {
                    ui.label("Controller PC");
                    if choose(ui, "controller", &mut m.controller, &pc_names) {
                        m.monitor.clear()
                    }
                    ui.end_row();
                    ui.label("Monitor on controller");
                    let choices = d.monitors.get(&m.controller);
                    if let Some(rows) = choices {
                        choose(ui, "monitor", &mut m.monitor, rows);
                    } else {
                        ui.label(if m.monitor.is_empty() {
                            "Waiting for monitors…"
                        } else {
                            &m.monitor
                        });
                    }
                    ui.end_row();
                    for (side, (_, name)) in pc_names.iter().enumerate() {
                        ui.label(format!("{name} input"));
                        choose(ui, name, &mut m.inputs[side], &inputs);
                        ui.end_row();
                    }
                });
            });
        }
        if let Some(i) = remove {
            form.monitors.remove(i);
        }
        if form.monitors.len() < 16 && ui.button("Add monitor").clicked() {
            let mut ports = ["HDMI-1".to_string(), "DP".to_string()];
            if form.pcs[1] == d.own {
                ports.swap(0, 1)
            }
            let unused = d
                .monitors
                .get(&d.own)
                .into_iter()
                .flatten()
                .filter(|(id, _)| {
                    !form
                        .monitors
                        .iter()
                        .any(|m| m.controller == d.own && m.monitor == *id)
                })
                .collect::<Vec<_>>();
            let monitor = if let [only] = unused.as_slice() {
                only.0.clone()
            } else {
                String::new()
            };
            form.monitors.push(Mapping {
                controller: d.own.clone(),
                monitor,
                inputs: ports,
            });
        }
        let valid = form.validate();
        if let Err(e) = &valid {
            ui.label(e);
        }
        let dirty = self.base.as_ref() != Some(form);
        ui.separator();
        let mut reload = false;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(valid.is_ok() && dirty, egui::Button::new("Apply"))
                .clicked()
            {
                match settings::save(&d.own, form.clone()) {
                    Ok(saved) => {
                        *form = saved.clone();
                        self.base = Some(saved);
                        self.notice =
                            "Saved on this PC. Changes sync while both plugins are connected."
                                .into();
                        self.next_scan = Instant::now();
                    }
                    Err(e) => self.notice = e,
                }
            }
            reload = ui
                .add_enabled(dirty, egui::Button::new("Reload saved setup"))
                .clicked();
        });
        if reload {
            self.reload();
            self.notice.clear()
        }
    }
}

impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.poll();
        ui.ctx()
            .request_repaint_after(Duration::from_millis(if self.scanning.is_some() {
                150
            } else {
                1000
            }));
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("KVM Switch");
                self.form(ui);
                if ui
                    .add_enabled(
                        self.scanning.is_none(),
                        egui::Button::new("Refresh devices"),
                    )
                    .clicked()
                {
                    self.scanning = Some(scan(None, true))
                }
                if !self.notice.is_empty() {
                    ui.label(&self.notice);
                }
            });
        });
    }
}

pub fn window() -> ExitCode {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Mickey · KVM Switch")
            .with_app_id("mickey-monitor-input-settings")
            .with_inner_size([650.0, 520.0]),
        ..Default::default()
    };
    match eframe::run_native(
        "mickey-monitor-input-settings",
        opts,
        Box::new(|_| Ok(Box::new(Editor::new()))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("KVM Switch: {e}");
            ExitCode::FAILURE
        }
    }
}
