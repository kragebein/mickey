//! Exchange inventories and the latest saved pair configuration over Mickey's data link.
use crate::settings::{self, Setup};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::process::Stdio;
use std::time::{Duration, Instant};

pub type Choices = Vec<(String, String)>;

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u8,
    monitors: Choices,
    setup: Option<Setup>,
}

pub struct Devices {
    pub own: String,
    pub peers: Choices,
    pub monitors: BTreeMap<String, Choices>,
    pub revisions: BTreeMap<String, settings::Revision>,
    pub warnings: Vec<String>,
}

fn exchange(peer: &str, local: &Snapshot) -> Result<Option<Snapshot>, String> {
    let bytes = serde_json::to_vec(local).map_err(|e| e.to_string())?;
    let mut child = crate::command()?
        .args(["plugins", "exchange", "monitor-input", peer])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let written = child.stdin.take().expect("piped stdin").write_all(&bytes);
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    written.map_err(|e| e.to_string())?;
    serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())
}

pub fn scan(own: &str, local: &Choices) -> Result<Devices, String> {
    let pcs: Choices =
        serde_json::from_str(&crate::ask(&["peers", "--keys"])?).map_err(|e| e.to_string())?;
    let db = settings::load()?;
    let mut devices = Devices {
        own: own.into(),
        peers: Vec::new(),
        monitors: BTreeMap::from([(own.into(), local.clone())]),
        revisions: BTreeMap::new(),
        warnings: Vec::new(),
    };
    for (name, key) in pcs {
        if key == own || devices.peers.iter().any(|(p, _)| p == &key) {
            continue;
        }
        let saved = db.get(own, &key);
        let snapshot = Snapshot {
            version: 1,
            monitors: local.clone(),
            setup: (saved.revision.0 > 0).then_some(saved),
        };
        match exchange(&key, &snapshot) {
            Ok(Some(remote)) if remote.version == 1 => {
                devices.monitors.insert(key.clone(), remote.monitors);
                if let Some(setup) = remote.setup {
                    let revision = setup.revision.clone();
                    match settings::merge(own, &key, setup) {
                        Ok(()) => {
                            devices.revisions.insert(key.clone(), revision);
                        }
                        Err(e) => devices.warnings.push(e),
                    }
                }
            }
            Ok(_) => (),
            Err(err) => devices.warnings.push(format!("{name}: {err}")),
        }
        devices.peers.push((key, name));
    }
    // A previously configured pair stays editable while its partner is offline.
    for setup in &db.setups {
        if let Some(i) = setup.pcs.iter().position(|key| key == own) {
            let peer = &setup.pcs[1 - i];
            if !devices.peers.iter().any(|(id, _)| id == peer) {
                devices.peers.push((
                    peer.clone(),
                    format!("Offline PC ({})", peer.chars().take(8).collect::<String>()),
                ));
            }
        }
    }
    Ok(devices)
}

pub fn inventory() -> Result<Choices, String> {
    let mut rows = crate::display::choices()?;
    // Bound advertisements even on hosts with many adapters or long driver error messages.
    rows.retain(|(id, _)| id.len() <= 128);
    rows.truncate(24);
    for (_, label) in &mut rows {
        *label = label.chars().take(80).collect();
    }
    Ok(rows)
}

pub fn follow(own: String) {
    let mut inventory = Vec::new();
    let mut last_scan = None;
    loop {
        if last_scan.is_none_or(|at: Instant| at.elapsed() >= Duration::from_secs(60)) {
            inventory = self::inventory().unwrap_or_default();
            last_scan = Some(Instant::now());
        }
        if let Err(err) = scan(&own, &inventory) {
            eprintln!("KVM discovery: {err}")
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}
