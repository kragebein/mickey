use crate::{
    Choices, Devices, ask, command,
    media::{Job, Mode, Worker},
    query,
    settings::{self, Route, Settings},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::BufRead,
    net::SocketAddr,
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Focus {
    #[default]
    Unknown,
    Sent(String),
    Returned(String),
    Entered(String),
    Left(String),
}
impl Focus {
    fn event(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if v["version"] != 1 {
            return;
        }
        let key = |field: &str| v[field].as_str().map(str::to_owned);
        match v["event"].as_str() {
            Some("ready") => *self = Self::Unknown,
            Some("local_handoff") => {
                *self = if let Some(k) = key("to") {
                    Self::Sent(k)
                } else if v.get("to") == Some(&Value::Null) {
                    key("from").map(Self::Returned).unwrap_or_default()
                } else {
                    Self::Unknown
                }
            }
            Some("peer_entered") => *self = key("peer").map(Self::Entered).unwrap_or_default(),
            Some("peer_left") => *self = key("peer").map(Self::Left).unwrap_or_default(),
            _ => (),
        }
    }
    // A departure alone cannot tell us which of several PCs gained focus.
    fn points_to(&self, remote: &Self, own: &str, peer: &str) -> bool {
        match (self, remote) {
            (Self::Sent(to), Self::Entered(from)) | (Self::Left(to), Self::Returned(from)) => {
                to == peer && from == own
            }
            _ => false,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Signal {
    version: u8,
    instance: u32,
    sequence: u64,
    seen_instance: Option<u32>,
    route: Route,
    focus: Focus,
    mics: Choices,
    ready: bool,
    offer: Option<Vec<u8>>,
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub peer: String,
    pub local: Choices,
    pub remote: Choices,
    pub message: String,
    pub level: u8,
}
struct Remote {
    last: Option<(u32, u64)>,
    seen: Option<(Signal, Instant)>,
}
impl Remote {
    fn new() -> Self {
        Self {
            last: None,
            seen: None,
        }
    }
    fn hear(&mut self, s: Signal) {
        let beat = (s.instance, s.sequence);
        if !self
            .last
            .is_some_and(|(id, seq)| id == s.instance && seq >= s.sequence)
        {
            self.last = Some(beat);
            self.seen = Some((s, Instant::now()))
        }
    }
    fn fresh(&self) -> Option<&Signal> {
        self.seen
            .as_ref()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(3))
            .map(|(s, _)| s)
    }
}

type Exchange = mpsc::Receiver<Result<Option<Signal>, String>>;
struct Session {
    own: String,
    peer: String,
    port: u16,
    address: SocketAddr,
    remote: Remote,
    exchange: Option<Exchange>,
    next_exchange: Instant,
    instance: u32,
    seq: u64,
    devices: Devices,
    inventory: Option<mpsc::Receiver<Result<Devices, String>>>,
    next_inventory: Instant,
    worker: Option<Worker>,
    retry: Instant,
    error: String,
    scan_error: String,
}
fn background<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> mpsc::Receiver<T> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}
impl Session {
    fn address(peer: &str) -> Result<(u16, SocketAddr), String> {
        let cfg = mickey_config::Config::load()?.ok_or("Missing Mickey configuration")?;
        let p = cfg
            .peers
            .iter()
            .find(|p| p.key.as_deref() == Some(peer))
            .ok_or("Select a paired PC with a known network address")?;
        let port = |p: u16| {
            p.checked_add(3)
                .ok_or("Mickey's input port is too high for microphone sharing")
        };
        Ok((
            port(cfg.this_pc.listen.port())?,
            SocketAddr::new(p.address.ip(), port(p.address.port())?),
        ))
    }
    fn new(own: String, peer: String) -> Result<Self, String> {
        let (port, address) = Self::address(&peer)?;
        let now = Instant::now();
        Ok(Self {
            own,
            peer,
            port,
            address,
            remote: Remote::new(),
            exchange: None,
            next_exchange: now,
            instance: mickey_audio::wire::StreamKey::new()?.id,
            seq: 0,
            devices: Devices::default(),
            inventory: None,
            next_inventory: now,
            worker: None,
            retry: now,
            error: String::new(),
            scan_error: String::new(),
        })
    }
    fn scan(&mut self) {
        if let Some(r) = &self.inventory
            && let Ok(result) = r.try_recv()
        {
            self.inventory = None;
            self.next_inventory = Instant::now() + Duration::from_secs(4);
            match result {
                Ok(d) => {
                    self.devices = d;
                    self.scan_error.clear()
                }
                Err(e) => {
                    self.devices = Devices::default();
                    self.scan_error = e
                }
            }
        }
        if self.inventory.is_none() && Instant::now() >= self.next_inventory {
            self.inventory = Some(background(|| {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                let data = query(command(exe).arg("devices"), None)?;
                serde_json::from_str(&data).map_err(|e| e.to_string())
            }))
        }
    }
    fn exchange(&mut self, route: &Route, focus: &Focus) -> Result<(), String> {
        if let Some(r) = &self.exchange
            && let Ok(reply) = r.try_recv()
        {
            self.exchange = None;
            match reply {
                Ok(Some(remote)) if remote.version == 1 => {
                    if remote.route.revision > route.revision {
                        settings::merge(&self.own, &self.peer, &remote.route)?
                    }
                    self.remote.hear(remote)
                }
                Ok(_) => self.remote.seen = None,
                Err(e) => {
                    self.remote.seen = None;
                    return Err(e);
                }
            }
        }
        if self.exchange.is_none() && Instant::now() >= self.next_exchange {
            self.next_exchange = Instant::now() + Duration::from_millis(450);
            self.seq += 1;
            let peer = self.peer.clone();
            let w = self.worker.as_ref().filter(|w| {
                w.ready
                    && match &w.job.mode {
                        Mode::Send(id) => route.source == self.own && id == &route.device,
                        Mode::Receive => route.source == self.peer,
                    }
            });
            let signal = Signal {
                version: 1,
                instance: self.instance,
                sequence: self.seq,
                seen_instance: self.remote.last.map(|(instance, _)| instance),
                route: route.clone(),
                focus: focus.clone(),
                mics: self.devices.mics.clone(),
                ready: w.is_some_and(|w| w.job.mode == Mode::Receive),
                offer: w.and_then(|w| w.offer.clone()),
            };
            self.exchange = Some(background(move || {
                let bytes = serde_json::to_vec(&signal).map_err(|e| e.to_string())?;
                let text = ask(&["plugins", "exchange", "microphone", &peer], Some(&bytes))?;
                serde_json::from_str(&text).map_err(|e| e.to_string())
            }))
        }
        Ok(())
    }
    fn tick(&mut self, s: &Settings, focus: &Focus) -> View {
        self.scan();
        let exchange_error = self.exchange(&s.route, focus).err();
        let remote = self.remote.fresh();
        // The data link caches snapshots. An echo proves the peer saw this run.
        let matched =
            remote.filter(|r| r.route == s.route && r.seen_instance == Some(self.instance));
        let valid = s.route.valid(&self.own, &self.peer);
        let sender = s.route.source == self.own;
        let available = self
            .devices
            .mics
            .iter()
            .any(|(id, _)| id == &s.route.device);
        let want_send = valid
            && sender
            && available
            && matched.is_some_and(|r| r.ready && focus.points_to(&r.focus, &self.own, &self.peer));
        let mode = if want_send {
            Some(Mode::Send(s.route.device.clone()))
        } else if valid && !sender && self.devices.output.is_some() {
            Some(Mode::Receive)
        } else {
            None
        };
        if self
            .worker
            .as_ref()
            .is_some_and(|w| Some(&w.job.mode) != mode.as_ref())
        {
            self.worker = None;
            self.error.clear();
            self.retry = Instant::now();
        }
        let key = matched
            .filter(|r| r.focus.points_to(focus, &self.peer, &self.own))
            .and_then(|r| r.offer.clone())
            .filter(|k| k.len() == 36);
        let result = (|| {
            if self.worker.is_none()
                && Instant::now() >= self.retry
                && let Some(mode) = mode
            {
                self.worker = Some(Worker::start(Job {
                    mode,
                    port: self.port,
                    peer: self.address,
                })?);
                self.error.clear();
            }
            if let Some(w) = &mut self.worker {
                w.poll()?;
                if w.job.mode == Mode::Receive {
                    w.listen_for(key.clone())?
                }
            }
            Ok::<_, String>(())
        })();
        if let Err(e) = result {
            self.worker = None;
            self.error = e;
            self.retry = Instant::now() + Duration::from_secs(2)
        }
        let message = if let Some(e) = exchange_error {
            e
        } else if !self.scan_error.is_empty() {
            self.scan_error.clone()
        } else if !self.error.is_empty() {
            self.error.clone()
        } else if !valid {
            "Choose a source PC and microphone.".into()
        } else if sender && !available {
            "Selected microphone disconnected.".into()
        } else if !sender && self.devices.output.is_none() {
            "Waiting for a recording device. On Windows, install VB-CABLE.".into()
        } else if remote.is_none() {
            "Waiting for microphone sharing on the paired PC.".into()
        } else if matched.is_none() {
            "Syncing microphone selection…".into()
        } else if want_send && self.worker.as_ref().is_some_and(|w| w.ready) {
            "Sending microphone to the paired PC".into()
        } else if !sender && key.is_some() {
            if self.worker.as_ref().is_some_and(Worker::receiving) {
                "Receiving microphone from the paired PC".into()
            } else {
                format!("Waiting for voice packets on UDP port {}.", self.port)
            }
        } else if sender && !matched.is_some_and(|r| r.ready) {
            "Waiting for the other PC’s virtual microphone.".into()
        } else {
            "Ready. Microphone follows keyboard focus.".into()
        };
        View {
            peer: self.peer.clone(),
            local: self.devices.mics.clone(),
            remote: remote.map(|r| r.mics.clone()).unwrap_or_default(),
            message,
            level: self.worker.as_ref().map_or(0, |w| w.level),
        }
    }
}

pub fn run() -> Result<(), String> {
    let (tx, events) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut focus = Focus::Unknown;
    let mut session: Option<Session> = None;
    let mut last = None;
    let mut updated = Instant::now();
    let mut failed_at: Option<Instant> = None;
    let mut next_address_check = Instant::now();
    loop {
        match events.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => focus.event(&line),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
        let s = settings::load()?;
        if !s.enabled || s.peer.is_empty() {
            session = None;
            if last.take().is_some() {
                let _ = std::fs::remove_file(settings::path("microphone-status.json")?);
            }
            continue;
        }
        let address_changed = if let Some(current) = &session
            && Instant::now() >= next_address_check
        {
            next_address_check = Instant::now() + Duration::from_secs(3);
            Session::address(&s.peer).ok() != Some((current.port, current.address))
        } else {
            false
        };
        if address_changed || session.as_ref().is_some_and(|v| v.peer != s.peer) {
            session = None;
            failed_at = None
        }
        if session.is_none() {
            if failed_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                continue;
            }
            match ask(&["id", "--key"], None).and_then(|own| Session::new(own, s.peer.clone())) {
                Ok(v) => session = Some(v),
                Err(e) => {
                    failed_at = Some(Instant::now());
                    settings::write(
                        &settings::path("microphone-status.json")?,
                        &View {
                            message: e,
                            peer: s.peer,
                            ..View::default()
                        },
                    )?;
                    continue;
                }
            }
        }
        let view = session.as_mut().unwrap().tick(&s, &focus);
        if last.as_ref() != Some(&view) || updated.elapsed() > Duration::from_secs(2) {
            settings::write(&settings::path("microphone-status.json")?, &view)?;
            updated = Instant::now();
            last = Some(view)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_heartbeats_cannot_renew_a_disconnected_peer() {
        let mut remote = Remote::new();
        let mut signal = Signal {
            version: 1,
            instance: 2,
            sequence: 3,
            seen_instance: Some(1),
            route: Route::default(),
            focus: Focus::Unknown,
            mics: vec![],
            ready: true,
            offer: None,
        };
        remote.hear(signal.clone());
        remote.seen.as_mut().unwrap().1 -= Duration::from_secs(4);
        remote.hear(signal.clone());
        assert!(remote.fresh().is_none());
        signal.sequence -= 1;
        remote.hear(signal.clone());
        assert!(remote.fresh().is_none());
        signal.sequence += 2;
        remote.hear(signal);
        assert!(remote.fresh().is_some());
    }
    #[test]
    fn both_keyboards_route_only_on_matching_handoffs() {
        let mut a = Focus::Unknown;
        let mut b = Focus::Unknown;
        a.event(r#"{"version":1,"event":"local_handoff","from":null,"to":"b"}"#);
        b.event(r#"{"version":1,"event":"peer_entered","peer":"a"}"#);
        assert!(a.points_to(&b, "a", "b"));
        assert!(!b.points_to(&a, "b", "a"));
        b.event(r#"{"version":1,"event":"peer_left","peer":"a"}"#);
        assert!(!a.points_to(&b, "a", "b"));
        assert!(!b.points_to(&a, "b", "a"));
        a.event(r#"{"version":1,"event":"local_handoff","from":"b","to":"c"}"#);
        assert!(!b.points_to(&a, "b", "a"));
        a.event(r#"{"version":1,"event":"local_handoff","from":"b","to":null}"#);
        assert!(b.points_to(&a, "b", "a"));
    }
}
