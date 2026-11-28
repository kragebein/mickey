pub fn input_for_event(
    line: &str,
    other_pc: &str,
    controller_input: u8,
    other_input: u8,
) -> Option<u8> {
    let event: serde_json::Value = serde_json::from_str(line).ok()?;
    if event["version"].as_u64() != Some(1) {
        return None;
    }
    let is_other = |field: &str| {
        event[field]
            .as_str()
            .is_some_and(|key| key.eq_ignore_ascii_case(other_pc))
    };
    match event["event"].as_str()? {
        "local_handoff" if is_other("to") => Some(other_input),
        "local_handoff" if is_other("from") && event.get("to")?.is_null() => Some(controller_input),
        "peer_entered" if is_other("peer") => Some(controller_input),
        "peer_left" if is_other("peer") => Some(other_input),
        _ => None,
    }
}

pub const INPUTS: &[(u8, &str)] = &[
    (15, "DP"),
    (16, "DP-2"),
    (17, "HDMI-1"),
    (18, "HDMI-2"),
    (1, "VGA-1"),
    (2, "VGA-2"),
    (3, "DVI-1"),
    (4, "DVI-2"),
];

pub fn input_name(code: u32) -> String {
    INPUTS
        .iter()
        .find(|(v, _)| u32::from(*v) == code)
        .map(|(_, n)| n.to_string())
        .unwrap_or_else(|| format!("vendor-specific ({code})"))
}

pub fn input_code(name: &str) -> Result<u8, String> {
    let name = if name.eq_ignore_ascii_case("DP-1") {
        "DP"
    } else {
        name
    };
    INPUTS
        .iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(v, _)| *v)
        .ok_or_else(|| {
            format!(
                "unknown input {name:?}; use DP, DP-2, HDMI-1, HDMI-2, VGA-1, VGA-2, DVI-1 or DVI-2"
            )
        })
}

use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Revision(pub u64, pub String);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Mapping {
    pub controller: String,
    pub monitor: String,
    // Indexed by Setup::pcs, whose order is the same on both PCs.
    pub inputs: [String; 2],
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub pcs: [String; 2],
    pub revision: Revision,
    pub monitors: Vec<Mapping>,
}

impl Setup {
    pub fn new(own: &str, other: &str) -> Self {
        let mut pcs = [own.to_string(), other.to_string()];
        pcs.sort();
        Self {
            pcs,
            revision: Revision::default(),
            monitors: vec![],
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.pcs[0] >= self.pcs[1]
            || self.pcs.iter().any(|k| {
                k.len() != 64
                    || !k
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        {
            return Err("Choose two different paired PCs.".into());
        }
        if self.monitors.len() > 16 {
            return Err("A setup supports up to 16 monitor mappings.".into());
        }
        let mut seen = std::collections::HashSet::new();
        for m in &self.monitors {
            if !self.pcs.contains(&m.controller)
                || m.monitor.is_empty()
                || m.monitor.len() > 128
                || m.monitor.chars().any(char::is_control)
            {
                return Err("Select a controller and monitor for each row.".into());
            }
            if !seen.insert((&m.controller, &m.monitor)) {
                return Err("This monitor is selected twice on the same controller.".into());
            }
            if input_code(&m.inputs[0])? == input_code(&m.inputs[1])? {
                return Err("Choose different inputs for the two PCs on each monitor.".into());
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    controller: String,
    other_pc: String,
    monitor: String,
    controller_input: String,
    other_input: String,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Database {
    pub setups: Vec<Setup>,
}

impl Database {
    pub fn get(&self, own: &str, other: &str) -> Setup {
        let empty = Setup::new(own, other);
        self.setups
            .iter()
            .find(|s| s.pcs == empty.pcs)
            .cloned()
            .unwrap_or(empty)
    }
    fn put(&mut self, setup: Setup) {
        self.setups.retain(|old| old.pcs != setup.pcs);
        self.setups.push(setup);
    }
}

fn read(path: &Path) -> Result<Database, String> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Format {
        Current(Database),
        Legacy(Legacy),
    }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if path
                .file_name()
                .is_some_and(|name| name == "kvm-switch-v2.json")
            {
                // Keep the legacy copy usable by an older build or an already open settings window.
                return read(&path.with_file_name("monitor-input.json"));
            }
            return Ok(Database::default());
        }
        Err(e) => return Err(e.to_string()),
    };
    match serde_json::from_reader(file).map_err(|e| format!("Reading KVM setup: {e}"))? {
        Format::Current(db) => Ok(db),
        Format::Legacy(old) => {
            let mut setup = Setup::new(&old.controller, &old.other_pc);
            let mut inputs = [old.controller_input, old.other_input];
            if setup.pcs[1] == old.controller {
                inputs.swap(0, 1)
            }
            setup.revision = Revision(1, old.controller.clone());
            setup.monitors.push(Mapping {
                controller: old.controller,
                monitor: old.monitor,
                inputs,
            });
            setup.validate()?;
            Ok(Database {
                setups: vec![setup],
            })
        }
    }
}
fn path() -> Result<std::path::PathBuf, String> {
    Ok(mickey_config::path()?.with_file_name("kvm-switch-v2.json"))
}
pub fn load() -> Result<Database, String> {
    read(&path()?)
}

fn update(
    path: &Path,
    edit: impl FnOnce(&mut Database) -> Result<bool, String>,
) -> Result<(), String> {
    let dir = path.parent().ok_or("missing settings directory")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => {
            "Another KVM settings update is in progress. Try again.".to_string()
        }
        fs::TryLockError::Error(e) => e.to_string(),
    })?;
    let mut db = read(path)?;
    if edit(&mut db)? {
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut temp, &db).map_err(|e| e.to_string())?;
        temp.persist(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn save(own: &str, setup: Setup) -> Result<Setup, String> {
    save_at(&path()?, own, setup)
}
fn save_at(path: &Path, own: &str, mut setup: Setup) -> Result<Setup, String> {
    setup.validate()?;
    update(path, |db| {
        if db.get(&setup.pcs[0], &setup.pcs[1]).revision != setup.revision {
            return Err(
                "The setup changed on another PC. Reload the saved setup before applying edits."
                    .into(),
            );
        }
        setup.revision = Revision(
            setup
                .revision
                .0
                .checked_add(1)
                .ok_or("revision limit reached")?,
            own.into(),
        );
        db.put(setup.clone());
        Ok(true)
    })?;
    Ok(setup)
}

pub fn merge(own: &str, peer: &str, setup: Setup) -> Result<(), String> {
    merge_at(&path()?, own, peer, setup)
}
fn merge_at(path: &Path, own: &str, peer: &str, setup: Setup) -> Result<(), String> {
    if setup.pcs != Setup::new(own, peer).pcs
        || !setup.pcs.contains(&setup.revision.1)
        || setup.revision.0 == 0
        || setup.revision.0 == u64::MAX
    {
        return Err("Invalid shared setup revision or PC pair.".into());
    }
    setup.validate()?;
    update(path, |db| {
        if setup.revision <= db.get(own, peer).revision {
            return Ok(false);
        }
        db.put(setup);
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn migrate_legacy_and_edit_two_controllers_from_either_pc() {
        let temp = tempfile::tempdir().unwrap();
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let pa = temp.path().join("a.json");
        let pb = temp.path().join("b.json");
        let legacy = json!({"controller":b,"other_pc":a,"monitor":"display1","controller_input":"HDMI-1","other_input":"DP"});
        fs::write(&pb, legacy.to_string()).unwrap();
        let old = read(&pb).unwrap().get(&b, &a);
        assert_eq!(old.monitors[0].inputs, ["DP", "HDMI-1"]);
        merge_at(&pa, &a, &b, old.clone()).unwrap();
        let mut from_a = read(&pa).unwrap().get(&a, &b);
        from_a.monitors.push(Mapping {
            controller: a.clone(),
            monitor: "dock".into(),
            inputs: ["HDMI-2".into(), "DP-2".into()],
        });
        let saved = save_at(&pa, &a, from_a).unwrap();
        merge_at(&pb, &b, &a, saved.clone()).unwrap();
        assert!(save_at(&pb, &b, old.clone()).is_err(), "stale editor");
        for (local, key, id, src, dst) in [(&a, &b, "dock", 18, 16), (&b, &a, "display1", 17, 15)] {
            for (event, input) in [
                (json!({"event":"local_handoff","from":null,"to":key}), dst),
                (json!({"event":"local_handoff","from":key,"to":null}), src),
                (json!({"event":"peer_entered","peer":key}), src),
                (json!({"event":"peer_left","peer":key}), dst),
            ] {
                let mut event = event;
                event["version"] = json!(1);
                let mut writes = vec![];
                crate::switch_mapped(&saved, local, &event.to_string(), |selector, v| {
                    writes.push((selector.to_owned(), v))
                });
                assert_eq!(writes, vec![(id.to_string(), input)]);
            }
        }
        let mut from_b = read(&pb).unwrap().get(&b, &a);
        from_b.monitors.clear();
        let cleared = save_at(&pb, &b, from_b).unwrap();
        merge_at(&pa, &a, &b, cleared.clone()).unwrap();
        merge_at(&pa, &a, &b, old).unwrap();
        assert_eq!(read(&pa).unwrap().get(&a, &b), cleared);
        assert!(merge_at(&pa, &a, &"ff".repeat(32), saved).is_err());
    }

    #[test]
    fn same_controller_switches_all_mapped_outputs_and_concurrent_edits_converge() {
        let temp = tempfile::tempdir().unwrap();
        let left = temp.path().join("left");
        let right = temp.path().join("right");
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let mut setup = Setup::new(&a, &b);
        for id in ["dp-1", "dp-2"] {
            setup.monitors.push(Mapping {
                controller: a.clone(),
                monitor: id.into(),
                inputs: ["HDMI-1".into(), "DP".into()],
            });
        }
        let from_a = save_at(&left, &a, setup.clone()).unwrap();
        setup.monitors[1].inputs[1] = "HDMI-2".into();
        let from_b = save_at(&right, &b, setup).unwrap();
        merge_at(&right, &b, &a, from_a).unwrap();
        merge_at(&left, &a, &b, from_b.clone()).unwrap();
        assert_eq!(
            read(&left).unwrap().get(&a, &b),
            read(&right).unwrap().get(&a, &b)
        );
        let mut writes = vec![];
        crate::switch_mapped(
            &from_b,
            &a,
            &json!({"version":1,"event":"local_handoff","to":b}).to_string(),
            |m, i| writes.push((m.to_owned(), i)),
        );
        assert_eq!(writes, [("dp-1".into(), 15), ("dp-2".into(), 18)]);
    }
}
