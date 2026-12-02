#![cfg_attr(windows, windows_subsystem = "windows")]
mod relay;
mod runtime;
mod ui;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::Duration,
};
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Device {
    bus: String,
    name: String,
    stamp: String,
    storage: bool,
    hub: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Port {
    id: String,
    label: String,
    device: Option<Device>,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Config {
    enabled: bool,
    host: bool,
    peer: String,
    port: String,
    mbps: u16,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            host: true,
            peer: String::new(),
            port: String::new(),
            mbps: 8,
        }
    }
}
fn file(name: &str) -> Result<PathBuf> {
    Ok(mickey_config::path()?.with_file_name(name))
}
fn read<T: serde::de::DeserializeOwned + Default>(p: &Path) -> Result<T> {
    match fs::File::open(p) {
        Ok(f) => serde_json::from_reader(f).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.to_string()),
    }
}
fn write<T: Serialize>(p: &Path, t: &T) -> Result<()> {
    let dir = p.parent().ok_or("Missing settings directory")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut f = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut f, t).map_err(|e| e.to_string())?;
    f.persist(p).map_err(|e| e.to_string())?;
    Ok(())
}
fn cmd(bin: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c
}
fn ask(args: &[&str], data: Option<&[u8]>) -> Result<String> {
    mickey_config::process::query(
        cmd(std::env::var_os("MICKEY_BIN").ok_or("Open from Mickey settings")?).args(args),
        data,
        Duration::from_secs(4),
    )
}
fn os(args: &[&str]) -> Result<String> {
    #[cfg(windows)]
    {
        use std::io::Write;
        let mut script = tempfile::Builder::new()
            .suffix(".ps1")
            .tempfile()
            .map_err(|e| e.to_string())?;
        // Windows PowerShell reads UTF-8 scripts with a BOM. Close the writer
        // before -File opens the script, and retain its path until the child exits.
        script
            .write_all(b"\xef\xbb\xbf")
            .and_then(|()| script.write_all(include_bytes!("windows.ps1")))
            .map_err(|e| e.to_string())?;
        let script_path = script.into_temp_path();
        let mut c = cmd("powershell.exe");
        c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script_path.as_os_str())
            .env("MICKEY_USB_ARGS", serde_json::to_string(args).unwrap());
        mickey_config::process::query(&mut c, None, Duration::from_secs(90))
    }
    #[cfg(target_os = "linux")]
    {
        mickey_config::process::query(
            cmd("python3")
                .args(["-I", "-c", include_str!("linux.py")])
                .args(args),
            None,
            Duration::from_secs(90),
        )
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = args;
        Err("USB sharing requires Windows or Linux".into())
    }
}

#[cfg(all(test, windows))]
#[test]
fn powershell_can_open_the_embedded_adapter() {
    // Exercise the real launcher without enumerating or changing USB devices.
    let error = os(&["unknown-operation"]).unwrap_err();
    assert!(error.contains("Unknown USB operation"), "{error}");
}
fn ports() -> Result<Vec<Port>> {
    serde_json::from_str(&os(&["ports"])?).map_err(|e| e.to_string())
}
fn main() -> ExitCode {
    let result = match std::env::args().nth(1).as_deref() {
        Some("settings") => ui::run(),
        Some("run") => runtime::run(),
        Some("ports") => os(&["ports"]).map(|s| println!("{s}")),
        _ => Err("Open USB Port Sharing from Mickey settings".into()),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
