//! Local consent and the pair's versioned choice of headset. Consent never travels.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub revision: (u64, String),
    pub source: String,
    pub device: String,
}
impl Route {
    pub fn valid(&self, own: &str, peer: &str) -> bool {
        let member = |key: &str| !key.is_empty() && (key == own || key == peer);
        self.revision.0 > 0
            && member(&self.revision.1)
            && member(&self.source)
            && !self.device.is_empty()
            && self.device.len() <= 1024
            && !self.device.chars().any(char::is_control)
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub enabled: bool,
    pub peer: String,
    pub route: Route,
}

pub fn path(name: &str) -> Result<PathBuf, String> {
    Ok(mickey_config::path()?.with_file_name(name))
}

pub fn load() -> Result<Settings, String> {
    match fs::File::open(path("microphone.json")?) {
        Ok(f) => serde_json::from_reader(f).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(e.to_string()),
    }
}
pub fn write(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let dir = path.parent().ok_or("Missing settings directory")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut file, value).map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn edit(change: impl FnOnce(&mut Settings) -> Result<(), String>) -> Result<(), String> {
    let path = path("microphone.json")?;
    fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let mut settings = load()?;
    let old = settings.clone();
    change(&mut settings)?;
    if settings != old {
        write(&path, &settings)?;
    }
    Ok(())
}

pub fn merge(own: &str, peer: &str, remote: &Route) -> Result<(), String> {
    if !remote.valid(own, peer) {
        return Ok(());
    }
    edit(|s| {
        if s.enabled && s.peer == peer && remote.revision > s.route.revision {
            s.route = remote.clone();
        }
        Ok(())
    })
}
