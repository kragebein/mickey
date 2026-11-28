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

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub controller: String,
    pub other_pc: String,
    pub monitor: String,
    pub controller_input: String,
    pub other_input: String,
}

pub fn load() -> Result<Option<Settings>, String> {
    let path = mickey_config::path()?.with_file_name("monitor-input.json");
    match std::fs::File::open(path) {
        Ok(file) => serde_json::from_reader(file)
            .map(Some)
            .map_err(|e| e.to_string()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

pub fn save(settings: &Settings) -> Result<(), String> {
    let path = mickey_config::path()?.with_file_name("monitor-input.json");
    let dir = path.parent().ok_or("missing configuration directory")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut file, settings).map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
