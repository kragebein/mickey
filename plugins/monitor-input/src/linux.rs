use ddc::Ddc;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// DRM maps a connector to its DDC adapter. Some MST drivers expose only
/// separate DPMST adapters, so list their device nodes as selectors too.
fn devices() -> Result<BTreeMap<String, PathBuf>, String> {
    let mut devices = BTreeMap::new();
    for entry in fs::read_dir("/sys/class/drm")
        .map_err(|err| err.to_string())?
        .flatten()
    {
        let path = entry.path();
        if fs::read_to_string(path.join("status"))
            .unwrap_or_default()
            .trim()
            != "connected"
        {
            continue;
        }
        if let Ok(adapter) = fs::canonicalize(path.join("ddc"))
            && let Some(bus) = adapter.file_name()
        {
            devices.insert(
                entry.file_name().to_string_lossy().into_owned(),
                Path::new("/dev").join(bus),
            );
        }
    }
    if let Ok(entries) = fs::read_dir("/sys/class/i2c-dev") {
        for entry in entries.flatten() {
            if fs::read_to_string(entry.path().join("name"))
                .unwrap_or_default()
                .trim()
                == "DPMST"
            {
                let bus = entry.file_name().to_string_lossy().into_owned();
                devices.insert(bus.clone(), Path::new("/dev").join(bus));
            }
        }
    }
    Ok(devices)
}

pub(crate) fn choices() -> Result<Vec<(String, String)>, String> {
    let mut options = Vec::new();
    let devices = devices()?;
    if devices.is_empty() {
        return Err(
            "no display DDC adapters found; check i2c-dev and the display connection".into(),
        );
    }
    for (selector, path) in devices {
        let input = ddc_i2c::from_i2c_device(&path)
            .map_err(|err| err.to_string())
            .and_then(|mut device| device.get_vcp_feature(0x60).map_err(|err| err.to_string()))
            .map(|value| super::input_name(value.value().into()))
            .unwrap_or_else(|err| format!("unavailable ({err})"));
        options.push((selector, format!("{} · {input}", path.display())));
    }
    Ok(options)
}

pub(super) fn switch(targets: &[(String, u8)]) -> Result<(), String> {
    let adapters = devices()?;
    for (selector, input) in targets {
        match adapters.get(selector) {
            Some(path) => {
                if let Err(e) = switch_one(path, *input) {
                    eprintln!("KVM Switch: {selector}: {e}")
                }
            }
            None => eprintln!("KVM Switch: {selector} is disconnected"),
        }
    }
    Ok(())
}
fn switch_one(path: &Path, input: u8) -> Result<(), String> {
    let mut device =
        ddc_i2c::from_i2c_device(path).map_err(|err| format!("{}: {err}", path.display()))?;
    device
        .set_vcp_feature(0x60, input.into())
        .map_err(|err| format!("{}: {err}", path.display()))
}
