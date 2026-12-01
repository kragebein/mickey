#![cfg_attr(windows, windows_subsystem = "windows")]
mod media;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
mod runtime;
mod settings;
mod ui;
#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::{Devices, Frame};
    pub fn devices() -> Result<Devices, String> {
        Err("Microphone sharing requires Windows or Linux with PipeWire".into())
    }
    pub struct Capture;
    impl Capture {
        pub fn open(_: &str) -> Result<Self, String> {
            Err("Unsupported platform".into())
        }
        pub fn read(&mut self, _: &mut Frame) -> Result<bool, String> {
            Err("Unsupported platform".into())
        }
    }
    pub struct Output;
    impl Output {
        pub fn open() -> Result<Self, String> {
            Err("Unsupported platform".into())
        }
        pub fn write(&mut self, _: &Frame) -> Result<(), String> {
            Err("Unsupported platform".into())
        }
    }
}
use serde::{Deserialize, Serialize};
use std::process::Command;
type Frame = [u8; mickey_audio::wire::PCM_BYTES];
type Choices = Vec<(String, String)>;
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Devices {
    mics: Choices,
    output: Option<String>,
}
fn command(bin: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}
fn query(cmd: &mut Command, input: Option<&[u8]>) -> Result<String, String> {
    mickey_config::process::query(cmd, input, std::time::Duration::from_secs(3))
}
fn ask(args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
    query(
        command(std::env::var_os("MICKEY_BIN").ok_or("Open this plugin through Mickey settings")?)
            .args(args),
        input,
    )
}
fn main() -> std::process::ExitCode {
    let action = std::env::args().nth(1);
    let res = match action.as_deref() {
        Some("settings") => ui::run(),
        Some("run") => runtime::run(),
        Some("media") => media::run(),
        Some("devices") => platform::devices()
            .and_then(|d| serde_json::to_writer(std::io::stdout(), &d).map_err(|e| e.to_string())),
        _ => Err("Expected run or settings".into()),
    };
    if let Err(e) = res {
        if action.as_deref() == Some("media") {
            println!("error {e}")
        } else {
            eprintln!("{e}")
        };
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}
