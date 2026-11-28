//! Ephemeral state from authenticated data links. Only the addressed peer receives a snapshot.
use crate::threads::LockAnyway;
use std::collections::HashMap;
use std::io::Read;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub(crate) const LIMIT: usize = 16 * 1024;
type Snapshots = HashMap<([u8; 32], String), (Instant, String)>;
static INBOX: LazyLock<Mutex<Snapshots>> = LazyLock::new(Default::default);
const TTL: Duration = Duration::from_secs(35);

pub fn valid(id: &str, state: &str) -> bool {
    super::valid_id(id)
        && state.len() <= LIMIT
        && !state.contains(['\n', '\r'])
        && serde_json::from_str::<serde_json::Value>(state).is_ok_and(|v| v.is_object())
}

pub fn receive(peer: [u8; 32], message: &str) {
    let Some((id, state)) = message.split_once('\n') else {
        return;
    };
    if !valid(id, state) {
        return;
    }
    let mut inbox = INBOX.lock_anyway();
    inbox.retain(|_, (at, _)| at.elapsed() < TTL);
    let key = (peer, id.to_owned());
    if inbox.len() < 128 || inbox.contains_key(&key) {
        inbox.insert(key, (Instant::now(), state.into()));
    }
}

pub fn latest(peer: [u8; 32], id: &str) -> String {
    INBOX
        .lock_anyway()
        .get(&(peer, id.into()))
        .filter(|(at, _)| at.elapsed() < TTL)
        .map_or_else(|| "null".into(), |(_, s)| s.clone())
}

pub fn cli(id: &str, peer: &[u8; 32]) -> Result<(), String> {
    let mut state = String::new();
    std::io::stdin()
        .take((LIMIT + 2) as u64)
        .read_to_string(&mut state)
        .map_err(|e| e.to_string())?;
    if state.len() > LIMIT + 1 || !valid(id, state.trim_end()) {
        return Err("expected a plugin ID and one JSON object (up to 16 KiB) on stdin".into());
    }
    let query = format!(
        "plugin-state {id} {}\n{}",
        crate::hex::encode(peer),
        state.trim_end()
    );
    let reply = crate::control::request(&query)?
        .next()
        .ok_or("Mickey closed the control channel")?
        .map_err(|e| e.to_string())?;
    if let Some(err) = reply.strip_prefix("error: ") {
        return Err(err.into());
    }
    println!("{reply}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_arrives_over_the_encrypted_data_link() {
        use crate::{clipboard::sync, net::group, test_util::link_pair};
        let (mut sender, receiver) = link_pair();
        let peer = *receiver.peer_key();
        let target = std::thread::spawn(move || {
            let _ = sync::answer(
                receiver,
                || None,
                || Err("unused".into()),
                |_| {},
                |kind, text| {
                    if kind == group::PLUGIN_STATE {
                        receive(peer, text)
                    }
                },
                || true,
                None,
            );
        });
        sender
            .send_bulk(&group::tagged(
                group::PLUGIN_STATE,
                "kvm\n{\"monitors\":[1,2]}",
            ))
            .unwrap();
        drop(sender);
        target.join().unwrap();
        assert_eq!(latest(peer, "kvm"), r#"{"monitors":[1,2]}"#);
    }

    #[test]
    fn snapshots_are_scoped_to_authenticated_sender_and_plugin() {
        receive([1; 32], "example\n{\"value\":1}");
        assert_eq!(latest([1; 32], "example"), r#"{"value":1}"#);
        assert_eq!(latest([2; 32], "example"), "null");
        assert_eq!(latest([1; 32], "other"), "null");
        receive([1; 32], "example\ninvalid");
        assert!(valid("example", &latest([1; 32], "example")));
    }
}
