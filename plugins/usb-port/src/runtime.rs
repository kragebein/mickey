use super::{
    Config, Device, Result, ask, file, os, ports, read,
    relay::{self, Offer, Relay},
    write,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::BufRead,
    net::SocketAddr,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Status {
    pub message: String,
    pub active: bool,
}
#[derive(Default, Serialize, Deserialize)]
struct Signal {
    version: u8,
    accept: bool,
    home: bool,
    sequence: u64,
    instance: u64,
    offer: Option<Offer>,
    released: String,
    message: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    port: String,
    device: Device,
}
fn restore(b: &Binding) -> Result<()> {
    os(&["unbind", &b.port, &b.device.bus, &b.device.stamp]).map(drop)
}
struct Export {
    offer: Offer,
    binding: Binding,
    relay: Relay,
}
struct Import {
    offer: Offer,
    relay: Relay,
}
impl Import {
    fn release(&self) -> Result<()> {
        let op = if self.offer.device.storage {
            "release-storage"
        } else {
            "release"
        };
        os(&[op, &self.relay.port.to_string(), &self.offer.device.bus]).map(drop)
    }
}
fn peer_address(id: &str) -> Result<(SocketAddr, u16)> {
    let cfg = mickey_config::Config::load()?.ok_or("Missing Mickey configuration")?;
    let peer = cfg
        .peers
        .iter()
        .find(|p| p.key.as_deref() == Some(id))
        .ok_or("Choose a paired PC with a known network address")?;
    let port = cfg
        .this_pc
        .listen
        .port()
        .checked_add(4)
        .ok_or("USB sharing port out of range")?;
    Ok((peer.address, port))
}
fn send(id: &str, local: &Signal) -> Result<Option<Signal>> {
    let data = serde_json::to_vec(local).map_err(|e| e.to_string())?;
    let text = ask(&["plugins", "exchange", "usb-port", id], Some(&data))?;
    let v: Option<Signal> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(v.filter(|s| s.version == 1))
}

#[derive(Clone, Copy)]
enum Focus {
    Peer,
    Here,
    CheckPeer,
}
struct Pair {
    config: Config,
    addr: SocketAddr,
    port: u16,
    focus: Focus,
    home: bool,
    export: Option<Export>,
    import: Option<Import>,
    released: String,
    heartbeat: Option<((u64, u64), Instant)>,
    confirmed: bool,
    instance: u64,
    seq: u64,
    retry_at: Instant,
    error: String,
    remote_message: String,
    receiver_ready: bool,
}
impl Pair {
    fn new(c: Config) -> Result<Self> {
        let (addr, port) = peer_address(&c.peer)?;
        Ok(Self {
            config: c,
            addr,
            port,
            focus: Focus::Here,
            home: false,
            export: None,
            import: None,
            released: String::new(),
            heartbeat: None,
            confirmed: false,
            instance: u64::from_ne_bytes(relay::secret()?[..8].try_into().unwrap()),
            seq: 0,
            retry_at: Instant::now(),
            error: String::new(),
            remote_message: String::new(),
            receiver_ready: false,
        })
    }
    fn active(&self) -> bool {
        self.export.is_some() || self.import.is_some()
    }
    fn event(&mut self, v: &Value) {
        if v["version"] != 1 {
            return;
        }
        let peer = self.config.peer.as_str();
        match v["event"].as_str() {
            Some("local_handoff") => {
                self.home = v["from"].as_str() == Some(peer) && v.get("to") == Some(&Value::Null);
                self.focus = if v["to"].as_str() == Some(peer) {
                    Focus::Peer
                } else {
                    Focus::Here
                }
            }
            Some("peer_entered") => {
                self.home = false;
                self.focus = Focus::Here
            }
            Some("peer_left") if v["peer"].as_str() == Some(peer) => self.focus = Focus::CheckPeer,
            _ => (),
        }
    }
    fn tick(&mut self, current: &Config) -> Result<String> {
        let enabled = current == &self.config && current.enabled;
        let readiness = if enabled && !self.config.host && !self.receiver_ready {
            os(&["ready"]).map(|_| self.receiver_ready = true)
        } else {
            Ok(())
        };
        self.seq += 1;
        let sig = Signal {
            version: 1,
            sequence: self.seq,
            instance: self.instance,
            accept: enabled && self.receiver_ready,
            home: self.home,
            offer: self.export.as_ref().map(|x| x.offer.clone()),
            released: self.released.clone(),
            message: self.error.chars().take(240).collect(),
        };
        let exchange = send(&self.config.peer, &sig);
        readiness?;
        let remote = match exchange {
            Ok(state) => state,
            Err(e) if !self.active() => return Err(e),
            Err(_) => None,
        };
        let fresh = remote.as_ref().is_some_and(|s| {
            let beat = (s.instance, s.sequence);
            let now = Instant::now();
            match &mut self.heartbeat {
                None => {
                    self.heartbeat = Some((beat, now));
                    false
                }
                Some((last, at)) if *last != beat => {
                    self.confirmed = last.0 == beat.0;
                    *last = beat;
                    *at = now;
                    self.confirmed
                }
                Some((_, at)) => at.elapsed() < Duration::from_secs(4) && self.confirmed,
            }
        });
        let peer = remote.as_ref().filter(|_| fresh);
        self.remote_message = peer.map(|s| s.message.clone()).unwrap_or_default();
        let wanted = enabled
            && match self.focus {
                Focus::Peer => true,
                Focus::Here => false,
                Focus::CheckPeer => peer.map_or(self.export.is_some(), |s| s.home),
            };
        if self.config.host {
            self.host(wanted, peer)
        } else {
            self.client(enabled, peer)
        }
    }
    fn host(&mut self, wanted: bool, remote: Option<&Signal>) -> Result<String> {
        if let Some(e) = self.export.as_mut() {
            e.offer.release = !wanted || remote.is_some_and(|s| !s.accept);
            let released = remote.is_some_and(|s| s.released == e.offer.token());
            let abandoned = remote.is_none()
                && self
                    .heartbeat
                    .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(15));
            if released
                || e.relay.finished()
                || ((e.offer.release || abandoned) && e.relay.withdraw_unused())
            {
                restore(&e.binding)?;
                self.export = None;
                clear_journal()?;
                return Ok(if released {
                    "Device returned to this PC."
                } else {
                    "USB connection closed. The port is back on this PC."
                }
                .into());
            }
            if e.offer.release {
                return Ok(if self.remote_message.is_empty() {
                    "Waiting for the receiving PC to safely release the device.".into()
                } else {
                    self.remote_message.clone()
                });
            }
            return Ok(format!(
                "Offering {} to the paired PC{}",
                e.offer.device.name,
                if self.remote_message.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", self.remote_message)
                }
            ));
        }
        if !wanted {
            return Ok("Port is local.".into());
        }
        if !remote.is_some_and(|s| s.accept) {
            return Ok("Waiting for the paired PC to enable receiving.".into());
        }
        let selection = ports()?
            .into_iter()
            .find(|p| p.id == self.config.port)
            .ok_or("Selected port or its hub is disconnected")?;
        let Some(device) = selection.device else {
            return Ok("Waiting for a device in the selected port.".into());
        };
        if device.hub {
            return Ok("This port contains a hub. Choose one of its downstream ports.".into());
        }
        let binding = Binding {
            port: selection.id,
            device: device.clone(),
        };
        let mut offer = Offer {
            key: relay::secret()?,
            device,
            port: self.port,
            mbps: self.config.mbps.clamp(1, 1000),
            release: false,
        };
        let relay = Relay::start(true, self.addr.ip(), offer.clone(), self.port)?;
        offer.port = relay.port;
        os(&[
            "bind",
            &binding.port,
            &binding.device.bus,
            &binding.device.stamp,
        ])?;
        if let Err(e) = write(&file("usb-port-binding.json")?, &binding) {
            restore(&binding)?;
            return Err(e);
        }
        self.export = Some(Export {
            offer,
            binding,
            relay,
        });
        Ok("Device shared. Waiting for USB/IP attachment.".into())
    }
    fn client(&mut self, enabled: bool, remote: Option<&Signal>) -> Result<String> {
        let offer = remote.and_then(|s| s.offer.as_ref());
        if let Some(i) = &self.import {
            if i.relay.finished() {
                self.released = i.offer.token();
                self.import = None;
                return Ok("USB connection ended.".into());
            }
            let same = offer.is_some_and(|o| o.key == i.offer.key);
            if !enabled || offer.is_some_and(|o| o.release) || (remote.is_some() && !same) {
                i.release()?;
                self.released = i.offer.token();
                self.import = None;
                return Ok("Device safely released.".into());
            }
            return Ok(format!("{} is attached to this PC.", i.offer.device.name));
        }
        let Some(o) = offer else {
            return Ok("Waiting for the host to share its selected port.".into());
        };
        if o.release || !enabled {
            self.released = o.token();
            return Ok("Device is on the host.".into());
        }
        if o.token() == self.released {
            return Ok("Waiting for the next handoff.".into());
        }
        let relay = Relay::start(false, self.addr.ip(), o.clone(), 0)?;
        os(&["attach", &relay.port.to_string(), &o.device.bus])?;
        self.import = Some(Import {
            offer: o.clone(),
            relay,
        });
        Ok("USB device attached.".into())
    }
}
fn clear_journal() -> Result<()> {
    match std::fs::remove_file(file("usb-port-binding.json")?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}
pub fn run() -> Result<()> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for s in std::io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Ok(v) = serde_json::from_str::<Value>(&s)
                && tx.send(v).is_err()
            {
                break;
            }
        }
    });
    let journal = file("usb-port-binding.json")?;
    if journal.exists() {
        let b: Binding =
            serde_json::from_reader(std::fs::File::open(&journal).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        restore(&b)?;
        clear_journal()?
    }
    let mut pair: Option<Pair> = None;
    let mut prior = String::new();
    loop {
        let c: Config = read(&file("usb-port.json")?)?;
        if pair.as_ref().is_some_and(|p| p.config != c && !p.active()) {
            pair = None
        }
        let message = (|| {
            if pair.is_none() {
                if !c.enabled {
                    return Ok("USB sharing is off.".to_owned());
                }
                pair = Some(Pair::new(c.clone())?)
            }
            let p = pair.as_mut().unwrap();
            if Instant::now() < p.retry_at {
                return Ok(p.error.clone());
            }
            match p.tick(&c) {
                Ok(m) => {
                    p.error.clear();
                    Ok(m)
                }
                Err(e) => {
                    p.error = e.clone();
                    p.retry_at = Instant::now() + Duration::from_secs(3);
                    Err(e)
                }
            }
        })()
        .unwrap_or_else(|e: String| e);
        if message != prior {
            write(
                &file("usb-port-status.json")?,
                &Status {
                    message: message.clone(),
                    active: pair.as_ref().is_some_and(Pair::active),
                },
            )?;
            prior = message;
        }
        match rx.recv_timeout(Duration::from_millis(550)) {
            Ok(v) => {
                if let Some(p) = &mut pair {
                    p.event(&v)
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}
