//! Switch a shared monitor when keyboard and mouse focus moves between two PCs.

#[cfg(windows)]
// Windows FFI lives in the repository’s platform directory and is compiled only by this plugin.
#[path = "../../../crates/mickey/src/platform/plugin_monitor_input.rs"]
mod display;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod display;

#[cfg(not(any(windows, target_os = "linux")))]
mod display {
    pub(super) fn choices() -> Result<Vec<(String, String)>, String> {
        Err("monitor input control requires Windows or Linux".into())
    }
    pub(super) fn switch(_: &[(String, u8)]) -> Result<(), String> {
        Err("monitor input control requires Windows or Linux".into())
    }
}

mod settings;
mod sync;
mod ui;

#[cfg(test)]
use settings::INPUTS;
use settings::{input_code, input_for_event, input_name};
use std::io::BufRead;
use std::process::{Command, ExitCode};

fn command() -> Result<Command, String> {
    let exe = std::env::var_os("MICKEY_BIN").ok_or("Open this plugin through Mickey settings.")?;
    #[allow(unused_mut)]
    let mut command = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    Ok(command)
}

fn ask(args: &[&str]) -> Result<String, String> {
    mickey_config::process::query(
        command()?.args(args),
        None,
        std::time::Duration::from_secs(8),
    )
    .map_err(|e| format!("mickey {}: {e}", args.join(" ")))
}

fn run() -> Result<(), String> {
    let own = ask(&["id", "--key"])?;
    let identity = own.clone();
    std::thread::spawn(move || sync::follow(identity));
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let mut targets = Vec::new();
        for setup in settings::load()?.setups {
            switch_mapped(&setup, &own, &line, |monitor, input| {
                targets.push((monitor.to_owned(), input))
            });
        }
        if !targets.is_empty()
            && let Err(err) = display::switch(&targets)
        {
            eprintln!("KVM Switch: {err}")
        }
    }
    Ok(())
}

fn switch_mapped(setup: &settings::Setup, own: &str, line: &str, mut switch: impl FnMut(&str, u8)) {
    let Some(index) = setup.pcs.iter().position(|pc| pc == own) else {
        return;
    };
    let Some(side) = input_for_event(line, &setup.pcs[1 - index], 0, 1) else {
        return;
    };
    let destination = if side == 0 { index } else { 1 - index };
    for monitor in setup.monitors.iter().filter(|m| m.controller == own) {
        if let Ok(input) = input_code(&monitor.inputs[destination]) {
            switch(&monitor.monitor, input)
        }
    }
}

fn main() -> ExitCode {
    let result = match std::env::args().nth(1).as_deref() {
        Some("settings") => return ui::window(),
        Some("run") => run(),
        #[cfg(windows)]
        Some("inspect-monitors") => display::choices(
            std::env::args().nth(2).as_deref() == Some("--inputs"),
        )
        .and_then(|rows| {
            serde_json::to_writer(std::io::stdout().lock(), &rows).map_err(|e| e.to_string())
        }),
        _ => Err("expected run or settings".into()),
    };
    if let Err(err) = result {
        eprintln!("monitor-input: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
#[cfg(test)]
mod tests {
    use super::input_for_event;
    use serde_json::json;

    #[test]
    fn monitor_ports_use_the_standard_mccs_names() {
        for &(code, name) in super::INPUTS {
            assert_eq!(super::input_code(name), Ok(code));
            assert_eq!(super::input_name(code.into()), name);
        }
        assert_eq!(super::input_code("dp-1"), Ok(15));
        assert_eq!(super::input_code("hdmi-2"), Ok(18));
        assert!(super::input_code("HDMI-3").is_err());
    }

    #[test]
    fn both_keyboards_switch_both_ways() {
        let peer = "ab".repeat(32);
        for (event, input) in [
            (json!({"event":"local_handoff","from":null,"to":peer}), 15),
            (json!({"event":"local_handoff","from":peer,"to":null}), 17),
            (json!({"event":"peer_entered","peer":peer}), 17),
            (json!({"event":"peer_left","peer":peer}), 15),
        ] {
            let mut event = event;
            event["version"] = json!(1);
            assert_eq!(
                input_for_event(&event.to_string(), &peer.to_uppercase(), 17, 15),
                Some(input)
            );
        }
    }

    #[test]
    fn other_peers_and_incomplete_or_unknown_events_do_not_switch() {
        let peer = "ab".repeat(32);
        for event in [
            json!({"version":1,"event":"local_handoff","from":peer,"to":"another peer"}),
            json!({"version":1,"event":"local_handoff","from":peer}),
            json!({"version":1,"event":"peer_entered","peer":"another peer"}),
            json!({"version":2,"event":"peer_left","peer":peer}),
            json!({"version":1,"event":"ready"}),
        ] {
            assert_eq!(input_for_event(&event.to_string(), &peer, 17, 15), None);
        }
    }
}
