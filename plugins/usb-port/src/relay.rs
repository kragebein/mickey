//! A USB/IP driver speaks to a loopback endpoint. Only a paired plugin holding
//! the per-offer key can open the selected device on the opposite endpoint.
use super::{Device, Result};
use serde::{Deserialize, Serialize};
use snow::{
    Builder, StatelessTransportState,
    resolvers::{CryptoResolver, DefaultResolver},
};
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Offer {
    pub key: [u8; 32],
    pub device: Device,
    pub port: u16,
    pub mbps: u16,
    pub release: bool,
}
impl Offer {
    pub fn token(&self) -> String {
        self.key[..12].iter().map(|b| format!("{b:02x}")).collect()
    }
}
pub fn secret() -> Result<[u8; 32]> {
    let mut k = [0; 32];
    DefaultResolver
        .resolve_rng()
        .ok_or("No secure random source")?
        .try_fill_bytes(&mut k)
        .map_err(|e| e.to_string())?;
    Ok(k)
}
fn io<T>(r: std::io::Result<T>) -> Result<T> {
    r.map_err(|e| e.to_string())
}
fn frame(s: &mut TcpStream, max: usize) -> Result<Vec<u8>> {
    let mut head = [0; 2];
    io(s.read_exact(&mut head))?;
    let n = u16::from_be_bytes(head) as usize;
    if n == 0 || n > max {
        return Err("Invalid USB tunnel frame".into());
    }
    let mut bytes = vec![0; n];
    io(s.read_exact(&mut bytes))?;
    Ok(bytes)
}
fn send(s: &mut TcpStream, bytes: &[u8]) -> Result<()> {
    io(s.write_all(&(bytes.len() as u16).to_be_bytes()))?;
    io(s.write_all(bytes))
}
fn handshake(s: &mut TcpStream, k: &[u8; 32], client: bool) -> Result<StatelessTransportState> {
    let b = Builder::new(
        "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s"
            .parse()
            .map_err(|_| "Noise configuration")?,
    )
    .prologue(b"Mickey USB port v1")
    .map_err(|e| e.to_string())?
    .psk(0, k)
    .map_err(|e| e.to_string())?;
    let mut h = if client {
        b.build_initiator()
    } else {
        b.build_responder()
    }
    .map_err(|e| e.to_string())?;
    let mut buf = [0; 256];
    for write in [client, !client] {
        if write {
            let n = h.write_message(&[], &mut buf).map_err(|e| e.to_string())?;
            send(s, &buf[..n])?;
        } else {
            h.read_message(&frame(s, 256)?, &mut buf)
                .map_err(|e| e.to_string())?;
        }
    }
    h.into_stateless_transport_mode().map_err(|e| e.to_string())
}
const BLOCK: usize = 4096;
const IMPORT: [u8; 8] = [1, 17, 128, 3, 0, 0, 0, 0];
fn request(bus: &str) -> Result<[u8; 40]> {
    if bus.is_empty()
        || bus.len() > 31
        || !bus
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.' || b == b'-')
    {
        return Err("Invalid USB/IP bus ID".into());
    }
    let mut q = [0; 40];
    q[..8].copy_from_slice(&IMPORT);
    q[8..8 + bus.len()].copy_from_slice(bus.as_bytes());
    Ok(q)
}
#[derive(Clone)]
struct Limit {
    next: Arc<Mutex<Instant>>,
    mbps: u16,
}
impl Limit {
    fn charge(&self, n: usize) {
        if self.mbps == 0 {
            return;
        }
        let at = {
            let mut next = self.next.lock().unwrap();
            *next = (*next).max(Instant::now())
                + Duration::from_secs_f64(n as f64 * 8. / (f64::from(self.mbps) * 1e6));
            *next
        };
        thread::sleep(at.saturating_duration_since(Instant::now()))
    }
}
#[derive(Default)]
struct Stop {
    flag: AtomicBool,
    sockets: Mutex<Vec<TcpStream>>,
}
impl Stop {
    fn track(&self, s: &TcpStream) -> Result<()> {
        let mut sockets = self.sockets.lock().unwrap();
        if self.flag.load(Ordering::Acquire) {
            return Err("USB session closed".into());
        }
        sockets.push(io(s.try_clone())?);
        Ok(())
    }
    fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
        for s in self.sockets.lock().unwrap().drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}
fn connected(addr: SocketAddr) -> Result<TcpStream> {
    io(TcpStream::connect_timeout(&addr, Duration::from_secs(4)))
}
fn pump(
    local: TcpStream,
    net: TcpStream,
    channel: StatelessTransportState,
    mbps: u16,
) -> Result<()> {
    io(net.set_read_timeout(None))?;
    io(net.set_write_timeout(None))?;
    let mut outgoing = io(net.try_clone())?;
    let mut reader = io(local.try_clone())?;
    let state = Arc::new(channel);
    let tx = state.clone();
    let limit = Limit {
        next: Arc::new(Mutex::new(Instant::now())),
        mbps,
    };
    let tx_limit = limit.clone();
    let writer = thread::spawn(move || {
        let result = (|| {
            let mut data = [0; BLOCK];
            let mut out = [0; BLOCK + 16];
            for nonce in 1..u64::MAX {
                let n = io(reader.read(&mut data))?;
                if n == 0 {
                    break;
                }
                let n = tx
                    .write_message(nonce, &data[..n], &mut out)
                    .map_err(|e| e.to_string())?;
                tx_limit.charge(n + 2);
                send(&mut outgoing, &out[..n])?;
            }
            Ok::<_, String>(())
        })();
        let _ = outgoing.shutdown(Shutdown::Both);
        let _ = reader.shutdown(Shutdown::Both);
        result
    });
    let mut incoming = net;
    let mut device = local;
    let result = (|| {
        let mut out = [0; BLOCK];
        for nonce in 1..u64::MAX {
            let packet = frame(&mut incoming, BLOCK + 16)?;
            let n = state
                .read_message(nonce, &packet, &mut out)
                .map_err(|e| e.to_string())?;
            limit.charge(packet.len() + 2);
            io(device.write_all(&out[..n]))?;
        }
        Ok(())
    })();
    let _ = incoming.shutdown(Shutdown::Both);
    let _ = device.shutdown(Shutdown::Both);
    let _ = writer.join();
    result
}

pub struct Relay {
    stop: Arc<Stop>,
    claimed: Arc<AtomicU8>,
    pub port: u16,
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.cancel()
    }
}
impl Relay {
    pub fn finished(&self) -> bool {
        self.stop.flag.load(Ordering::Acquire)
    }
    pub fn withdraw_unused(&self) -> bool {
        self.claimed
            .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub fn start(host: bool, peer: IpAddr, offer: Offer, local_port: u16) -> Result<Self> {
        #[cfg(windows)]
        let backend = 3240;
        #[cfg(not(windows))]
        let backend = 3241;
        Self::open(host, peer, offer, local_port, backend)
    }
    fn open(host: bool, peer: IpAddr, offer: Offer, local_port: u16, backend: u16) -> Result<Self> {
        let ip = if host && peer.is_ipv6() {
            std::net::Ipv6Addr::UNSPECIFIED.into()
        } else if host {
            Ipv4Addr::UNSPECIFIED.into()
        } else {
            IpAddr::from(Ipv4Addr::LOCALHOST)
        };
        let listen = io(TcpListener::bind(SocketAddr::new(ip, local_port)))?;
        let port = io(listen.local_addr())?.port();
        io(listen.set_nonblocking(true))?;
        let stop = Arc::new(Stop::default());
        let guard = stop.clone();
        let claimed = Arc::new(AtomicU8::new(0));
        let session = claimed.clone();
        thread::spawn(move || {
            let result = (|| {
                let req = request(&offer.device.bus)?;
                let stream = loop {
                    if guard.flag.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    match listen.accept() {
                        Ok((s, from)) if !host || from.ip() == peer => break s,
                        Ok(_) => continue,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(30))
                        }
                        Err(e) => return Err(e.to_string()),
                    }
                };
                // Winsock inherits the listener's nonblocking mode. Only accept()
                // is polled; the handshake and both USB stream pumps wait for I/O.
                io(stream.set_nonblocking(false))?;
                session
                    .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                    .map_err(|_| "Offer withdrawn")?;
                guard.track(&stream)?;
                let (mut net, mut native) = if host {
                    (stream, None)
                } else {
                    let mut driver = stream;
                    io(driver.set_read_timeout(Some(Duration::from_secs(5))))?;
                    let mut q = [0; 40];
                    io(driver.read_exact(&mut q))?;
                    if q != req {
                        return Err("Unexpected USB/IP import request".into());
                    }
                    io(driver.set_read_timeout(None))?;
                    let n = connected(SocketAddr::new(peer, offer.port))?;
                    guard.track(&n)?;
                    (n, Some(driver))
                };
                io(net.set_nodelay(true))?;
                io(net.set_read_timeout(Some(Duration::from_secs(5))))?;
                io(net.set_write_timeout(Some(Duration::from_secs(5))))?;
                let cipher = handshake(&mut net, &offer.key, !host)?;
                let mut proof = [0; 64];
                if host {
                    let len = cipher
                        .read_message(0, &frame(&mut net, 64)?, &mut proof)
                        .map_err(|e| e.to_string())?;
                    if proof[..len] != req {
                        return Err("USB import does not match the shared port".into());
                    }
                    let mut s = connected((Ipv4Addr::LOCALHOST, backend).into())?;
                    guard.track(&s)?;
                    io(s.write_all(&req))?;
                    native = Some(s)
                } else {
                    let n = cipher
                        .write_message(0, &req, &mut proof)
                        .map_err(|e| e.to_string())?;
                    send(&mut net, &proof[..n])?;
                }
                let cap = if offer.device.storage {
                    offer.mbps.clamp(1, 1000)
                } else {
                    0
                };
                pump(native.unwrap(), net, cipher, cap)
            })();
            guard.cancel();
            if let Err(e) = result {
                eprintln!("USB session ended: {e}");
            }
        });
        Ok(Self {
            stop,
            claimed,
            port,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Offer {
            key: secret().unwrap(),
            device: Device {
                bus: "2-1.3".into(),
                stamp: String::new(),
                name: "Test drive".into(),
                storage: true,
                hub: false,
            },
            port: 0,
            mbps: 100,
            release: false,
        }
    }

    #[test]
    fn forwards_only_selected_import_across_authenticated_tunnel() {
        let native = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let peer = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let mut o = offer();
        let expected = request(&o.device.bus).unwrap();
        let host = Relay::open(
            true,
            peer,
            o.clone(),
            0,
            native.local_addr().unwrap().port(),
        )
        .unwrap();
        o.port = host.port;
        let client = Relay::open(false, peer, o, 0, 0).unwrap();
        let mut driver = TcpStream::connect((Ipv4Addr::LOCALHOST, client.port)).unwrap();
        driver
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        driver.write_all(&expected).unwrap();
        native.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut backend = loop {
            match native.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("{e}"),
            }
        };
        backend.set_nonblocking(false).unwrap();
        backend
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut received = [0; 40];
        backend.read_exact(&mut received).unwrap();
        assert_eq!(received, expected);
        // A real driver sends no transfers until usbipd replies to the import.
        thread::sleep(Duration::from_millis(50));
        let import_ok = [0x01, 0x11, 0, 3, 0, 0, 0, 0];
        backend.write_all(&import_ok).unwrap();
        let mut reply = [0; 8];
        driver.read_exact(&mut reply).unwrap();
        assert_eq!(reply, import_ok);
        driver.write_all(b"request").unwrap();
        let mut transfer = [0; 7];
        backend.read_exact(&mut transfer).unwrap();
        assert_eq!(&transfer, b"request");
        assert!(!host.withdraw_unused());
    }

    #[test]
    fn device_mismatch_and_wrong_pair_key_leave_backend_unopened() {
        let peer = IpAddr::V4(Ipv4Addr::LOCALHOST);
        for wrong_key in [false, true] {
            let native = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            native.set_nonblocking(true).unwrap();
            let mut o = offer();
            let host = Relay::open(
                true,
                peer,
                o.clone(),
                0,
                native.local_addr().unwrap().port(),
            )
            .unwrap();
            o.port = host.port;
            if wrong_key {
                o.key = secret().unwrap();
            } else {
                o.device.bus = "9-9".into();
            }
            let req = request(&o.device.bus).unwrap();
            let client = Relay::open(false, peer, o, 0, 0).unwrap();
            let mut driver = TcpStream::connect((Ipv4Addr::LOCALHOST, client.port)).unwrap();
            driver
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            driver.write_all(&req).unwrap();
            let mut b = [0; 1];
            assert_eq!(driver.read(&mut b).unwrap(), 0);
            assert_eq!(
                native.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }
}
