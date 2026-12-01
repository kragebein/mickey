//! Isolate potentially blocked audio drivers. Closing the parent pipe stops capture even
//! when the plugin host kills the parent without running destructors.
use crate::{Frame, platform};
use mickey_audio::{
    jitter::{Jitter, Turn},
    wire::{Opener, PCM_BYTES, Sealer, StreamKey},
};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::net::{SocketAddr, UdpSocket};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Send(String),
    Receive,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub mode: Mode,
    pub port: u16,
    pub peer: SocketAddr,
}

#[derive(Serialize, Deserialize)]
struct Start {
    job: Job,
    key: Option<Vec<u8>>,
}

pub struct Worker {
    pub job: Job,
    child: Child,
    pub offer: Option<Vec<u8>>,
    installed: Option<Vec<u8>>,
    reports: mpsc::Receiver<String>,
    pub ready: bool,
    pub level: u8,
    last_audio: Option<Instant>,
}
impl Worker {
    pub fn start(job: Job) -> Result<Self, String> {
        let offer = match job.mode {
            Mode::Send(_) => Some(StreamKey::new()?.to_bytes()),
            Mode::Receive => None,
        };
        let mut child = crate::command(std::env::current_exe().map_err(|e| e.to_string())?)
            .arg("media")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let (tx, reports) = mpsc::channel();
        let output = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for s in std::io::BufReader::new(output)
                .lines()
                .map_while(Result::ok)
            {
                if tx.send(s).is_err() {
                    break;
                }
            }
        });
        let mut w = Self {
            job,
            child,
            offer,
            installed: None,
            reports,
            ready: false,
            level: 0,
            last_audio: None,
        };
        w.line(&Start {
            job: w.job.clone(),
            key: w.offer.clone(),
        })?;
        Ok(w)
    }
    fn line(&mut self, value: &impl Serialize) -> Result<(), String> {
        let stdin = self
            .child
            .stdin
            .as_mut()
            .ok_or("Microphone worker closed")?;
        writeln!(
            stdin,
            "{}",
            serde_json::to_string(value).map_err(|e| e.to_string())?
        )
        .map_err(|e| e.to_string())
    }
    pub fn listen_for(&mut self, key: Option<Vec<u8>>) -> Result<(), String> {
        if self.installed != key {
            self.line(&key)?;
            self.last_audio = None;
            self.installed = key
        }
        Ok(())
    }
    pub fn receiving(&self) -> bool {
        self.last_audio
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
    }
    pub fn poll(&mut self) -> Result<(), String> {
        while let Ok(s) = self.reports.try_recv() {
            if s == "ready" {
                self.ready = true
            } else if s == "audio" {
                self.last_audio = Some(Instant::now());
            } else if let Some(e) = s.strip_prefix("error ") {
                return Err(e.into());
            } else if let Some(n) = s.strip_prefix("level ") {
                self.level = n.parse().unwrap_or(0)
            }
        }
        if self.child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err("Audio device closed or disconnected".into());
        }
        Ok(())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn run() -> Result<(), String> {
    let mut lines = std::io::BufReader::new(std::io::stdin()).lines();
    let start: Start = serde_json::from_str(
        &lines
            .next()
            .ok_or("Missing audio setup")?
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let stream = Arc::new(Mutex::new(None));
    let control = stream.clone();
    std::thread::spawn(move || {
        for line in lines.map_while(Result::ok) {
            let Ok(bytes) = serde_json::from_str::<Option<Vec<u8>>>(&line) else {
                break;
            };
            let mut state = control.lock().unwrap();
            *state = bytes
                .as_deref()
                .and_then(StreamKey::from_bytes)
                .map(|k| (Opener::new(&k), Jitter::default()));
        }
        std::process::exit(0)
    });
    let socket = UdpSocket::bind(SocketAddr::new(
        if start.job.peer.is_ipv4() {
            [0, 0, 0, 0].into()
        } else {
            std::net::Ipv6Addr::UNSPECIFIED.into()
        },
        start.job.port,
    ))
    .map_err(|e| format!("Opening microphone UDP port {}: {e}", start.job.port))?;
    socket.connect(start.job.peer).map_err(|e| e.to_string())?;
    match start.job.mode {
        Mode::Send(id) => {
            let mut source = platform::Capture::open(&id)?;
            let key = start
                .key
                .as_deref()
                .and_then(StreamKey::from_bytes)
                .ok_or("Missing microphone stream key")?;
            let mut seal = Sealer::new(&key);
            let mut frame = [0; PCM_BYTES];
            println!("ready");
            let mut meter = Meter::new();
            loop {
                if source.read(&mut frame)? {
                    meter.report(&frame);
                    let packet = seal.seal(&frame);
                    if let Err(e) = socket.send(&packet)
                        && e.kind() != std::io::ErrorKind::ConnectionRefused
                    {
                        return Err(e.to_string());
                    }
                }
            }
        }
        Mode::Receive => {
            let mut output = platform::Output::open()?;
            let input = socket.try_clone().map_err(|e| e.to_string())?;
            let incoming = stream.clone();
            std::thread::spawn(move || {
                let mut buf = [0; 1500];
                let mut last_report = None;
                loop {
                    match input.recv(&mut buf) {
                        Ok(n) => {
                            let mut state = incoming.lock().unwrap();
                            if let Some((open, jitter)) = state.as_mut()
                                && let Some((seq, pcm)) = open.open(&buf[..n])
                            {
                                jitter.push(seq, pcm);
                                if last_report.is_none_or(|t: Instant| {
                                    t.elapsed() >= Duration::from_millis(400)
                                }) {
                                    println!("audio");
                                    last_report = Some(Instant::now());
                                }
                            }
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(30)),
                    }
                }
            });
            // Open a return path on stateful LAN firewalls, including before the first frame.
            std::thread::spawn(move || {
                loop {
                    let _ = socket.send(b"mic");
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
            let silence = [0; PCM_BYTES];
            let mut meter = Meter::new();
            println!("ready");
            loop {
                let turn = stream.lock().unwrap().as_mut().map(|(_, j)| j.pull());
                let pcm = match &turn {
                    Some(Turn::Sound(frame)) => frame.as_ref(),
                    _ => &silence,
                };
                meter.report(pcm);
                output.write(pcm)?;
            }
        }
    }
}
struct Meter {
    since: Instant,
    peak: u16,
}
impl Meter {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            peak: 0,
        }
    }
    fn report(&mut self, pcm: &Frame) {
        for bytes in pcm.as_chunks::<2>().0 {
            self.peak = self.peak.max(i16::from_le_bytes(*bytes).unsigned_abs())
        }
        if self.since.elapsed() >= Duration::from_millis(250) {
            println!("level {}", u32::from(self.peak) * 100 / 32768);
            self.peak = 0;
            self.since = Instant::now();
        }
    }
}
