use super::{Devices, Frame};
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};

#[path = "../../../crates/mickey/src/platform/plugin_child_linux.rs"]
mod child_lifetime;

const VIRTUAL: &str = "mickey_shared_microphone";
pub fn devices() -> Result<Devices, String> {
    let out = crate::query(&mut Command::new("pw-dump"), None)?;
    let rows: Vec<serde_json::Value> = serde_json::from_str(&out).map_err(|e| e.to_string())?;
    let mut mics = vec![];
    for row in rows {
        let p = &row["info"]["props"];
        if p["media.class"] != "Audio/Source" || p["node.virtual"] == true {
            continue;
        }
        if let Some(id) = p["node.name"].as_str()
            && id != VIRTUAL
        {
            mics.push((
                id.to_owned(),
                p["node.description"].as_str().unwrap_or(id).to_owned(),
            ))
        }
    }
    Ok(Devices {
        mics,
        output: Some(VIRTUAL.into()),
    })
}

struct Pipe {
    child: Child,
}
impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn stream(args: &[&str], capture: bool) -> Result<Pipe, String> {
    let mut cmd = Command::new("pw-cat");
    cmd.args(args).args([
        "--raw",
        "--rate",
        "48000",
        "--channels",
        "2",
        "--format",
        "s16",
        "--latency",
        "10ms",
        "-",
    ]);
    if capture {
        cmd.stdin(Stdio::null()).stdout(Stdio::piped());
    } else {
        cmd.stdin(Stdio::piped()).stdout(Stdio::null());
    }
    child_lifetime::stop_with_parent(&mut cmd);
    cmd.spawn()
        .map(|child| Pipe { child })
        .map_err(|e| format!("Starting pw-cat: {e}"))
}

pub struct Capture(Pipe);
impl Capture {
    pub fn open(id: &str) -> Result<Self, String> {
        if !devices()?.mics.iter().any(|(k, _)| k == id) {
            return Err("Selected microphone disconnected".into());
        }
        stream(
            &[
                "--record",
                "--target",
                id,
                "--properties",
                "node.dont-reconnect=true node.dont-fallback=true",
            ],
            true,
        )
        .map(Self)
    }
    pub fn read(&mut self, frame: &mut Frame) -> Result<bool, String> {
        self.0
            .child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(frame)
            .map_err(|e| e.to_string())?;
        Ok(true)
    }
}
pub struct Output(Pipe);
impl Output {
    pub fn open() -> Result<Self, String> {
        stream(&["--playback","--target","0","--properties",
        "media.class=Audio/Source node.name=mickey_shared_microphone node.description=\"Mickey Microphone\" node.virtual=true node.always-process=true priority.session=0"],false).map(Self)
    }
    pub fn write(&mut self, frame: &Frame) -> Result<(), String> {
        self.0
            .child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(frame)
            .map_err(|e| e.to_string())
    }
}
