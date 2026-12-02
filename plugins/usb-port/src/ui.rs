use super::{Config, Port, Result, ask, file, os, ports, read, runtime::Status, write};
use eframe::egui;
use std::{sync::mpsc, time::Duration};
type Choices = Vec<(String, String)>;
struct Inventory {
    peers: Choices,
    ports: Vec<Port>,
    error: String,
}
fn background<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> mpsc::Receiver<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}
fn scan(host: bool) -> mpsc::Receiver<Inventory> {
    background(move || {
        let peers = ask(&["peers", "--keys"], None)
            .and_then(|t| serde_json::from_str::<Choices>(&t).map_err(|e| e.to_string()));
        let ports = if host { ports() } else { Ok(Vec::new()) };
        let error = [peers.as_ref().err(), ports.as_ref().err()]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        Inventory {
            peers: peers
                .unwrap_or_default()
                .into_iter()
                .map(|(n, k)| (k, n))
                .collect(),
            ports: ports.unwrap_or_default(),
            error,
        }
    })
}
struct Editor {
    form: Config,
    saved: Config,
    inventory: Inventory,
    scan: Option<mpsc::Receiver<Inventory>>,
    operation: Option<mpsc::Receiver<Result<String>>>,
    notice: String,
}
fn choice(ui: &mut egui::Ui, label: &str, value: &mut String, items: &Choices) {
    let name = items
        .iter()
        .find(|(id, _)| id == value)
        .map(|(_, n)| n.as_str())
        .unwrap_or(if value.is_empty() {
            "Select…"
        } else {
            "Disconnected"
        });
    ui.label(label);
    egui::ComboBox::from_id_salt(label)
        .width(380.)
        .selected_text(name)
        .show_ui(ui, |ui| {
            for (id, title) in items {
                ui.selectable_value(value, id.clone(), title);
            }
        });
}
impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if let Some(rx) = &self.scan
            && let Ok(v) = rx.try_recv()
        {
            self.scan = None;
            self.inventory = v;
            if self.form.peer.is_empty()
                && let [(key, _)] = self.inventory.peers.as_slice()
            {
                self.form.peer = key.clone()
            }
        }
        if let Some(rx) = &self.operation
            && let Ok(v) = rx.try_recv()
        {
            self.operation = None;
            self.notice = v.unwrap_or_else(|e| e);
            if let Ok(p) = file("usb-port.json")
                && let Ok(c) = read(&p)
            {
                self.saved = c
            }
        }
        ui.ctx().request_repaint_after(Duration::from_millis(450));
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("USB port sharing");
            ui.add_enabled_ui(self.operation.is_none(), |ui| {
                ui.checkbox(&mut self.form.enabled, "Enable USB sharing on this PC");
                ui.horizontal(|ui| {
                    if ui.radio_value(&mut self.form.host, true, "Share a port here").changed() { self.scan = Some(scan(true)); }
                    ui.radio_value(&mut self.form.host, false, "Receive from a paired PC");
                });
                choice(ui, "Paired PC", &mut self.form.peer, &self.inventory.peers);
                if self.form.host {
                    let rows = self.inventory.ports.iter().map(|p| {
                        let name = p.device.as_ref().map_or("Empty", |d| d.name.as_str());
                        (p.id.clone(), format!("{} · {name}", p.label))
                    }).collect();
                    choice(ui, "Physical port", &mut self.form.port, &rows);
                    ui.horizontal(|ui| {
                        ui.label("Storage bandwidth limit");
                        ui.add(egui::DragValue::new(&mut self.form.mbps).range(1..=1000).suffix(" Mbit/s"));
                    });
                    ui.label("Reads and writes share this limit. A busy drive stays attached until it can be safely ejected.");
                }
                ui.horizontal(|ui| {
                    let valid = !self.form.enabled || (!self.form.peer.is_empty() && (!self.form.host || !self.form.port.is_empty()));
                    if ui.add_enabled(valid && self.saved != self.form, egui::Button::new("Apply")).clicked() {
                        let c = self.form.clone();
                        self.operation = Some(background(move || {
                            if c.enabled {
                                ask(&["plugins", "enable", "usb-port"], None)?;
                            }
                            write(&file("usb-port.json")?, &c)?;
                            Ok("Settings saved.".into())
                        }));
                    }
                    if ui.add_enabled(self.scan.is_none(), egui::Button::new("Refresh ports and PCs")).clicked() {
                        self.scan = Some(scan(self.form.host));
                    }
                });
                if cfg!(windows) && self.form.host {
                    ui.label("Driver setup blocks direct LAN access to usbipd-win on TCP 3240.");
                }
                if ui.button("Set up USB drivers on this PC").clicked() {
                    let role = if self.form.host { "host" } else { "receive" };
                    self.operation = Some(background(move || {
                        os(&["prepare", role]).map(|_| "USB backend is ready.".into())
                    }));
                }
            });
            if self.operation.is_some() { ui.label("Waiting for the operating system…"); }
            if self.scan.is_some() { ui.label("Looking for USB ports…"); }
            ui.label(&self.inventory.error);
            ui.label(&self.notice);
            if let Ok(path) = file("usb-port-status.json") && let Ok(s) = read::<Status>(&path) {
                ui.label(s.message);
            }
        });
    }
}
pub fn run() -> Result<()> {
    let config = read::<Config>(&file("usb-port.json")?)?;
    let editor = Editor {
        form: config.clone(),
        saved: config.clone(),
        inventory: Inventory {
            peers: vec![],
            ports: vec![],
            error: String::new(),
        },
        scan: Some(scan(config.host)),
        operation: None,
        notice: String::new(),
    };
    eframe::run_native(
        "Mickey · USB port sharing",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([590., 420.]),
            ..Default::default()
        },
        Box::new(move |_| Ok(Box::new(editor))),
    )
    .map_err(|e| e.to_string())
}
