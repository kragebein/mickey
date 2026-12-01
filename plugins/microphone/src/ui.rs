use crate::{
    Choices,
    runtime::View,
    settings::{self, Route, Settings},
};
use eframe::egui;
use std::{
    fs,
    time::{Duration, Instant},
};

struct Editor {
    own: String,
    peers: Choices,
    notice: String,
    refresh: Instant,
    s: Settings,
    view: View,
    identity: Option<std::sync::mpsc::Receiver<Result<(String, Choices), String>>>,
}
fn identities() -> std::sync::mpsc::Receiver<Result<(String, Choices), String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send((|| {
            let own = crate::ask(&["id", "--key"], None)?;
            let peers: Vec<(String, String)> =
                serde_json::from_str(&crate::ask(&["peers", "--keys"], None)?)
                    .map_err(|e| e.to_string())?;
            Ok((
                own,
                peers.into_iter().map(|(name, key)| (key, name)).collect(),
            ))
        })());
    });
    rx
}
impl Editor {
    fn new() -> Self {
        Self {
            own: String::new(),
            peers: vec![],
            notice: String::new(),
            refresh: Instant::now(),
            s: Settings::default(),
            view: View::default(),
            identity: Some(identities()),
        }
    }
    fn refresh(&mut self) {
        if let Some(rx) = &self.identity
            && let Ok(result) = rx.try_recv()
        {
            self.identity = None;
            match result {
                Ok((own, p)) => {
                    self.own = own;
                    self.peers = p
                }
                Err(e) => self.notice = e,
            }
        }
        if Instant::now() < self.refresh {
            return;
        }
        self.refresh = Instant::now() + Duration::from_millis(300);
        match settings::load() {
            Ok(s) => self.s = s,
            Err(e) => self.notice = e,
        }
        self.view = if self.s.enabled {
            settings::path("microphone-status.json")
                .ok()
                .and_then(|p| {
                    let age = p.metadata().ok()?.modified().ok()?.elapsed().ok()?;
                    if age > Duration::from_secs(6) {
                        return None;
                    }
                    let v: View = serde_json::from_reader(fs::File::open(p).ok()?).ok()?;
                    (v.peer == self.s.peer).then_some(v)
                })
                .unwrap_or_default()
        } else {
            View::default()
        };
    }
    fn save(&mut self, change: impl FnOnce(&mut Settings) -> Result<(), String>) {
        match settings::edit(change) {
            Ok(()) => {
                self.notice.clear();
                self.refresh = Instant::now();
                self.refresh()
            }
            Err(e) => self.notice = e,
        }
    }
}
fn choose(
    ui: &mut egui::Ui,
    id: &str,
    value: &str,
    choices: &Choices,
    empty: &str,
) -> Option<String> {
    let label = choices
        .iter()
        .find(|(k, _)| k == value)
        .map(|(_, n)| n.as_str())
        .unwrap_or(if value.is_empty() { empty } else { value });
    let mut selected = None;
    egui::ComboBox::from_id_salt(id)
        .width(320.)
        .selected_text(label)
        .show_ui(ui, |ui| {
            for (key, name) in choices {
                if ui.selectable_label(key == value, name).clicked() {
                    selected = Some(key.clone())
                }
            }
        });
    selected
}
impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.refresh();
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        egui::CentralPanel::default().show(ui,|ui|{
            ui.heading("Microphone sharing");
            let mut enabled=self.s.enabled;
            if ui.checkbox(&mut enabled,"Enable microphone sharing on this PC").changed(){
                let only=match self.peers.as_slice(){[(key,_)]=>Some(key.clone()),_=>None};
                self.save(|s|{s.enabled=enabled;if s.peer.is_empty() && let Some(peer)=only{s.peer=peer}Ok(())})
            }
            if self.s.enabled{
                ui.label("Paired PC");
                if let Some(peer)=choose(ui,"peer",&self.s.peer,&self.peers,"Choose a paired PC") && peer!=self.s.peer {
                    self.save(|s|{s.peer=peer;s.route=Route::default();Ok(())})
                }
                if !self.s.peer.is_empty() && !self.own.is_empty(){
                    ui.label("Share this microphone when the other PC has keyboard focus");
                    let peer_name=self.peers.iter().find(|(k,_)|k==&self.s.peer).map_or("Paired PC",|(_,v)|v);
                    let selected=if self.s.route.device.is_empty(){ "Choose a microphone".into() }else{
                        let local=self.s.route.source==self.own;
                        let rows=if local{&self.view.local}else{&self.view.remote};
                        let name=rows.iter().find(|(id,_)|id==&self.s.route.device).map_or("Disconnected microphone",|(_,n)|n);
                        format!("{} · {name}",if local{"This PC"}else{peer_name})
                    };
                    let mut choice=None;
                    egui::ComboBox::from_id_salt("mic").width(400.).selected_text(selected).show_ui(ui,|ui|{
                        for (key,pc,rows) in [(&self.own,"This PC",&self.view.local),(&self.s.peer,peer_name,&self.view.remote)]{
                            for (id,name) in rows{
                                if ui.selectable_label(self.s.route.source==*key && self.s.route.device==*id,format!("{pc} · {name}")).clicked(){
                                    choice=Some((key.clone(),id.clone()))
                                }
                            }
                        }
                    });
                    if let Some((source,device))=choice{
                        let old=self.s.clone();let author=self.own.clone();
                        self.save(|s|{
                            if *s!=old{return Err("The setup changed. Select the microphone again.".into())}
                            s.route=Route{revision:(s.route.revision.0.checked_add(1).ok_or("Revision limit reached")?,author),source,device};
                            Ok(())
                        })
                    }
                }
                ui.separator();
                ui.label(if self.view.message.is_empty(){"Enable the plugin on both PCs and select each other."}else{&self.view.message});
                ui.add(egui::ProgressBar::new(f32::from(self.view.level)/100.).text("Microphone level"));
                #[cfg(windows)] ui.label("For incoming voice, select CABLE Output (VB-Audio Virtual Cable) as the game’s microphone.");
                #[cfg(target_os="linux")] ui.label("For incoming voice, select Mickey Microphone as the game’s microphone.");
            }
            if ui.small_button("Refresh paired PCs").clicked() && self.identity.is_none(){self.identity=Some(identities())}
            if !self.notice.is_empty(){ui.label(&self.notice);}
        });
    }
}
pub fn run() -> Result<(), String> {
    eframe::run_native(
        "Mickey · Microphone sharing",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([540., 320.]),
            ..Default::default()
        },
        Box::new(|_| Ok(Box::new(Editor::new()))),
    )
    .map_err(|e| e.to_string())
}
