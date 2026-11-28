use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR,
    SetVCPFeature,
};
use windows::Win32::Foundation::{HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::core::BOOL;

const INPUT_SOURCE: u8 = 0x60;
struct MonitorGroup {
    device: String,
    physical: Vec<PHYSICAL_MONITOR>,
}

impl Drop for MonitorGroup {
    fn drop(&mut self) {
        // SAFETY: these handles were acquired together and are owned by this group.
        let _ = unsafe { DestroyPhysicalMonitors(&self.physical) };
    }
}

impl MonitorGroup {
    fn open(monitor: HMONITOR) -> windows::core::Result<Option<Self>> {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of_val(&info) as u32;
        let mut count = 0;
        // SAFETY: monitor came from EnumDisplayMonitors. The pointers are
        // writable and cbSize identifies the extended GDI structure.
        unsafe {
            GetMonitorInfoW(monitor, (&raw mut info).cast()).ok()?;
            GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count)?;
        }
        if count == 0 {
            return Ok(None);
        }
        let mut physical = vec![PHYSICAL_MONITOR::default(); count as usize];
        // SAFETY: the array has the size returned by the enumeration API.
        unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, &mut physical)? };
        Ok(Some(Self {
            device: wide_string(&info.szDevice),
            physical,
        }))
    }

    fn monitors(&self) -> impl Iterator<Item = (String, String, HANDLE)> + '_ {
        self.physical.iter().enumerate().map(|(index, monitor)| {
            // On 32-bit Windows this Win32 structure is packed.
            let description = monitor.szPhysicalMonitorDescription;
            (
                format!("{}:{index}", self.device),
                wide_string(&description),
                monitor.hPhysicalMonitor,
            )
        })
    }
}

fn wide_string(text: &[u16]) -> String {
    let end = text
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end]).trim().to_string()
}

fn monitor_groups() -> Result<Vec<MonitorGroup>, String> {
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: data points to the vector lent to this synchronous callback.
        let monitors = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        monitors.push(monitor);
        BOOL(1)
    }

    let mut monitors = Vec::<HMONITOR>::new();
    // SAFETY: the callback uses the vector only during this synchronous call.
    unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM((&mut monitors as *mut Vec<HMONITOR>) as isize),
        )
        .ok()
    }
    .map_err(|err| format!("enumerating Windows displays: {err}"))?;
    let mut groups = Vec::new();
    for monitor in monitors {
        match MonitorGroup::open(monitor) {
            Ok(Some(group)) => groups.push(group),
            Ok(None) => {}
            Err(err) => eprintln!("mickey-monitor-input: opening a Windows display: {err}"),
        }
    }
    if groups.is_empty() {
        return Err("Windows exposes no physical monitors".into());
    }
    Ok(groups)
}

pub(crate) fn choices(read_inputs: bool) -> Result<Vec<(String, String)>, String> {
    let mut options = Vec::new();
    for group in monitor_groups()? {
        for (device, description, handle) in group.monitors() {
            if !read_inputs {
                options.push((device.clone(), format!("{description} · {device}")));
                continue;
            }
            let mut value = 0;
            // SAFETY: the group owns the handle and value is writable.
            let ok = unsafe {
                GetVCPFeatureAndVCPFeatureReply(handle, INPUT_SOURCE, None, &mut value, None)
            };
            let input = if ok != 0 {
                super::input_name(value)
            } else {
                format!("input unavailable ({})", std::io::Error::last_os_error())
            };
            options.push((device, format!("{description} · {input}")));
        }
    }
    Ok(options)
}

pub(super) fn switch(targets: &[(String, u8)]) -> Result<(), String> {
    // Resolve this handoff against a single topology before any input change can renumber displays.
    let groups = monitor_groups()?;
    for (selector, input) in targets {
        if let Err(err) = switch_one(&groups, selector, *input) {
            eprintln!("KVM Switch: {selector}: {err}")
        }
    }
    Ok(())
}

fn switch_one(groups: &[MonitorGroup], selector: &str, input: u8) -> Result<(), String> {
    let mut matches =
        groups
            .iter()
            .flat_map(MonitorGroup::monitors)
            .filter(|(device, description, _)| {
                device.eq_ignore_ascii_case(selector)
                    || (!description.is_empty() && description.eq_ignore_ascii_case(selector))
            });
    let (_, _, handle) = matches
        .next()
        .ok_or_else(|| format!("no Windows monitor matches {selector:?}; run list"))?;
    if matches.next().is_some() {
        return Err(format!(
            "multiple monitors match {selector:?}; run list and use a device identifier"
        ));
    }
    // SAFETY: groups still owns the selected handle. VCP 0x60 is input source.
    if unsafe { SetVCPFeature(handle, INPUT_SOURCE, u32::from(input)) } == 0 {
        let err = std::io::Error::last_os_error();
        return Err(format!(
            "Windows refused input {input} for {selector:?}: {err}"
        ));
    }
    Ok(())
}
