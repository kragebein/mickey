//! Exchange inventories and the latest saved pair configuration over Mickey's data link.
use crate::settings::{self, Setup};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
    let text = mickey_config::process::query(
        crate::command()?.args(["plugins", "exchange", "monitor-input", peer]),
        Some(&bytes),
        Duration::from_secs(8),
    )?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

pub fn scan(own: &str, local: &Choices) -> Result<Devices, String> {
    let peers = crate::ask(&["peers", "--keys"])
        .and_then(|text| serde_json::from_str::<Choices>(&text).map_err(|e| e.to_string()));
    let db = settings::load()?;
    let mut devices = Devices {
        own: own.into(),
        peers: Vec::new(),
        monitors: BTreeMap::from([(own.into(), local.clone())]),
        revisions: BTreeMap::new(),
        warnings: Vec::new(),
    };
    let pcs = peers.unwrap_or_else(|e| {
        devices.warnings.push(e);
        Vec::new()
    });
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

pub fn inventory(_read_inputs: bool) -> Result<Choices, String> {
    #[cfg(windows)]
    let mut rows: Choices = {
        use std::os::windows::process::CommandExt;
        let mut cmd =
            std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        cmd.creation_flags(0x0800_0000).arg("inspect-monitors");
        if _read_inputs {
            cmd.arg("--inputs");
        }
        let text = mickey_config::process::query(&mut cmd, None, Duration::from_secs(10)).map_err(
            |e| format!("Windows monitor discovery: {e}. Use Refresh devices to retry."),
        )?;
        serde_json::from_str(&text).map_err(|e| e.to_string())?
    };
    #[cfg(not(windows))]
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
            if let Ok(found) = self::inventory(false) {
                inventory = found;
            }
            last_scan = Some(Instant::now());
        }
        if let Err(err) = scan(&own, &inventory) {
            eprintln!("KVM discovery: {err}")
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}
