//! macOS collector: `system_profiler` for the inventory, `ioreg` for the Neural Engine, SMC for fans.

use crate::data::{Facts, Section};
use serde_json::Value;
use std::process::Command;

fn output(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn profile(types: &[&str]) -> Value {
    let mut args = vec!["-json", "-detailLevel", "mini"];
    args.extend_from_slice(types);
    serde_json::from_str(&output("/usr/sbin/system_profiler", &args)).unwrap_or(Value::Null)
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s
            .trim_start_matches("spdisplays_")
            .trim_start_matches("sppci_")
            .trim_start_matches("attrib_")
            .replace("TRUE", "Yes")
            .replace("FALSE", "No"),
        Value::Bool(b) => if *b { "Yes" } else { "No" }.to_string(),
        Value::Array(a) => a
            .iter()
            .filter(|x| !x.is_object())
            .map(text)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Null | Value::Object(_) => String::new(),
        other => other.to_string(),
    }
}

/// "sppower_battery_cycle_count" becomes "Battery cycle count".
fn label(key: &str) -> String {
    match key {
        "SPMemoryDataType" => return "Size".to_string(),
        "spdisplays_mtlgpufamilysupport" => return "Metal support".to_string(),
        "coreaudio_device_srate" => return "Sample rate (Hz)".to_string(),
        "device_rssi" => return "Signal (RSSI)".to_string(),
        "dimm_manufacturer" => return "Manufacturer".to_string(),
        "dimm_type" => return "Type".to_string(),
        _ => {}
    }
    let mut k = key.trim_start_matches('_');
    for prefix in [
        "spdisplays_",
        "sppci_",
        "sppower_",
        "spusb_",
        "spnvme_",
        "spcamera_",
        "coreaudio_",
        "controller_",
        "device_",
        "USBDeviceKey",
        "USBKey",
        "spnetwork_",
    ] {
        k = k.strip_prefix(prefix).unwrap_or(k);
    }
    let k = k.trim_end_matches("_key").replace(['_', '-'], " ");
    let mut out = String::new();
    let mut prev_lower = false;
    for c in k.chars() {
        if c.is_uppercase() && prev_lower {
            out.push(' ');
        }
        prev_lower = c.is_lowercase();
        out.push(c);
    }
    let mut chars = out.chars();
    match chars.next() {
        Some(f) => f.to_uppercase().chain(chars).collect(),
        None => out,
    }
}

/// Turns any `system_profiler` tree into flat sections, one per named thing.
fn walk(kind: &str, name: &str, v: &Value, stable: bool, out: &mut Vec<Section>) {
    let Value::Object(map) = v else { return };
    let title = if name.is_empty() {
        kind.to_string()
    } else {
        format!("{kind}: {name}")
    };
    let mut section = Section {
        title,
        stable,
        ..Default::default()
    };
    let mut children = Vec::new();
    for (key, value) in map {
        match value {
            _ if key == "_name" => {}
            Value::Object(_) => children.push((label(key), value)),
            Value::Array(a) if a.iter().any(Value::is_object) => {
                for item in a {
                    let n = item.get("_name").map(text).unwrap_or_default();
                    // Bluetooth lists are `[{ "<device name>": {..} }]`.
                    match item.as_object() {
                        Some(o) if n.is_empty() && o.values().all(Value::is_object) => {
                            children.extend(o.iter().map(|(k, v)| (k.clone(), v)))
                        }
                        _ => children.push((n, item)),
                    }
                }
            }
            _ => section.row(label(key), text(value)),
        }
    }
    let at = out.len();
    let kind = if kind == "Bluetooth" { "Bluetooth device" } else { kind };
    for (n, child) in children {
        // Monitors come and go; they are not parts of the computer.
        walk(
            kind,
            &label_child(&n),
            child,
            stable && !kind.starts_with("Graphics"),
            out,
        );
    }
    // Sleep timers and wake schedules are settings, not hardware.
    let settings = section
        .rows
        .iter()
        .any(|(k, _)| k == "Eventtype" || k.ends_with("Sleep Timer"));
    if !section.rows.is_empty() && !settings {
        out.insert(at, section);
    }
}

fn label_child(name: &str) -> String {
    name.trim_start_matches('_').replace('_', " ")
}

const INVENTORY: [(&str, &str, bool); 12] = [
    ("SPHardwareDataType", "Computer", true),
    ("SPDisplaysDataType", "Graphics and displays", true),
    ("SPMemoryDataType", "Memory", true),
    ("SPNVMeDataType", "Storage", true),
    ("SPSerialATADataType", "Storage (SATA)", true),
    ("SPCameraDataType", "Camera", false),
    ("SPAudioDataType", "Audio", false),
    ("SPUSBHostDataType", "USB", false),
    ("SPThunderboltDataType", "Thunderbolt", false),
    ("SPBluetoothDataType", "Bluetooth", false),
    ("SPNetworkDataType", "Network", false),
    ("SPPowerDataType", "Power and battery", false),
];

pub fn hardware() -> Vec<Section> {
    let types: Vec<&str> = INVENTORY.iter().map(|t| t.0).collect();
    let data = profile(&types);
    let mut out = Vec::new();
    for (key, kind, stable) in INVENTORY {
        for item in data.get(key).and_then(Value::as_array).into_iter().flatten() {
            let name = item.get("_name").map(text).unwrap_or_default();
            // Skip internal ids such as "SPHardwareDataType" or "hardware_overview".
            let name = if name.starts_with("SP") || name.contains("_") {
                String::new()
            } else {
                name
            };
            walk(kind, &name, item, stable, &mut out);
        }
    }
    out.extend(wifi());
    out
}

/// The current connection, read straight from CoreWLAN: the system report takes seconds because it scans.
fn wifi() -> Option<Section> {
    use objc2_core_wlan::{CWChannelBand, CWPHYMode, CWWiFiClient};
    // SAFETY: plain getters on the shared client; each returns zero or nil when there is no connection.
    unsafe {
        let interface = CWWiFiClient::sharedWiFiClient().interface()?;
        let signal = interface.rssiValue();
        if signal == 0 {
            return None;
        }
        let mut s = Section::new("Wi-Fi connection");
        let phy = match interface.activePHYMode() {
            CWPHYMode::Mode11a => "802.11a",
            CWPHYMode::Mode11b => "802.11b",
            CWPHYMode::Mode11g => "802.11g",
            CWPHYMode::Mode11n => "802.11n",
            CWPHYMode::Mode11ac => "802.11ac",
            CWPHYMode::Mode11ax => "802.11ax",
            // Wi-Fi 7, newer than the binding.
            CWPHYMode(7) => "802.11be",
            _ => "",
        };
        s.row("Generation", crate::data::wifi_generation(phy));
        s.row("Standard", phy);
        s.row(
            "Signal / noise",
            format!("{signal} dBm / {} dBm", interface.noiseMeasurement()),
        );
        if let Some(channel) = interface.wlanChannel() {
            let band = match channel.channelBand() {
                CWChannelBand::Band2GHz => " (2.4 GHz)",
                CWChannelBand::Band5GHz => " (5 GHz)",
                CWChannelBand::Band6GHz => " (6 GHz)",
                _ => "",
            };
            s.row("Channel", format!("{}{band}", channel.channelNumber()));
        }
        let rate = interface.transmitRate();
        if rate > 0.0 {
            s.row("Link speed", format!("{rate:.0} Mbit/s"));
        }
        Some(s)
    }
}

/// Reads one on/off protection. `None` when the tool's answer is not understood.
fn switch(cmd: &str, args: &[&str], on: &str, off: &str) -> Option<bool> {
    let answer = output(cmd, args);
    if answer.contains(on) {
        Some(true)
    } else {
        answer.contains(off).then_some(false)
    }
}

fn security(facts: &mut Facts) -> Section {
    let checks = [
        (
            "Disk encryption (FileVault)",
            switch("/usr/bin/fdesetup", &["status"], "FileVault is On", "FileVault is Off"),
        ),
        (
            "Firewall",
            switch(
                "/usr/libexec/ApplicationFirewall/socketfilterfw",
                &["--getglobalstate"],
                "enabled",
                "disabled",
            ),
        ),
        (
            "System Integrity Protection",
            switch("/usr/bin/csrutil", &["status"], "status: enabled", "status: disabled"),
        ),
        (
            "App checking (Gatekeeper)",
            switch(
                "/usr/sbin/spctl",
                &["--status"],
                "assessments enabled",
                "assessments disabled",
            ),
        ),
    ];
    let mut s = Section::new("Security");
    for (name, state) in checks {
        if state == Some(false) {
            facts.security_off.push(name.to_string());
        }
        s.row(
            name,
            match state {
                Some(true) => "On",
                Some(false) => "Off",
                None => "Could not read",
            },
        );
    }
    s
}

/// `ioreg` prints negative currents as their unsigned 64-bit pattern.
fn ioreg_number(dump: &str, key: &str) -> Option<i64> {
    let rest = dump.split(&format!("\"{key}\" = ")).nth(1)?;
    let word = rest.split_whitespace().next()?;
    word.parse::<i64>()
        .ok()
        .or_else(|| word.parse::<u64>().ok().map(|n| n as i64))
}

fn charger(facts: &mut Facts, power: &Value) -> Option<Section> {
    let dump = output("/usr/sbin/ioreg", &["-r", "-c", "AppleSmartBattery", "-w0"]);
    let milliamps = ioreg_number(&dump, "Amperage")?;
    let plugged_in = dump.contains("\"ExternalConnected\" = Yes");
    facts.draining_on_power = crate::data::draining(plugged_in, milliamps);
    let mut s = Section::new("Charger");
    s.row("Plugged in", if plugged_in { "Yes" } else { "No" });
    for item in power.as_array().into_iter().flatten() {
        let watts = text(&item["sppower_ac_charger_watts"]);
        if plugged_in && !watts.is_empty() {
            s.row("Charger power", format!("{watts} W"));
        }
    }
    let verdict = match (plugged_in, milliamps) {
        _ if facts.draining_on_power => "Battery draining: weak charger, or a charge limit",
        (false, _) => "Running on battery",
        (true, m) if m > 100 => "Charging the battery",
        _ => "Keeping up (battery held steady)",
    };
    s.row("Right now", verdict);
    Some(s)
}

fn upgrade_advice() -> Section {
    let mut s = Section::new("Upgrade advice");
    if cfg!(target_arch = "aarch64") {
        s.row("Memory", "Built into the chip package. It cannot be upgraded.");
    } else {
        s.row(
            "Memory",
            "Depends on the model. Check Apple's specifications for yours.",
        );
    }
    s.row(
        "Internal storage",
        "Not user-upgradeable on most Macs. External drives work.",
    );
    s
}

fn ane_property(dump: &str, key: &str) -> Option<String> {
    let rest = &dump[dump.find(&format!("\"{key}\"="))? + key.len() + 3..];
    let end = rest.find([',', '}'])?;
    Some(rest[..end].trim_matches('"').to_string())
}

/// Fills the Computer, Graphics and Neural Engine cards of the Overview tab.
pub fn overview(facts: &mut Facts) -> Vec<Section> {
    let data = profile(&["SPHardwareDataType", "SPDisplaysDataType"]);
    let mut out = Vec::new();

    let hw = &data["SPHardwareDataType"][0];
    let mut computer = Section::stable("Computer");
    computer.row("Model", text(&hw["machine_name"]));
    computer.row("Model identifier", text(&hw["machine_model"]));
    computer.row("Chip", text(&hw["chip_type"]));
    computer.row("Serial number", text(&hw["serial_number"]));
    out.push(computer);

    facts.unified_memory = cfg!(target_arch = "aarch64");
    for gpu in data["SPDisplaysDataType"].as_array().into_iter().flatten() {
        let mut s = Section::stable("Graphics (GPU)");
        s.row("Name", text(&gpu["sppci_model"]));
        s.row("GPU cores", text(&gpu["sppci_cores"]));
        s.row("Video memory", text(&gpu["spdisplays_vram"]));
        s.row("Metal", text(&gpu["spdisplays_mtlgpufamilysupport"]));
        out.push(s);
        let mut screens = Section::new("Displays");
        for d in gpu["spdisplays_ndrvs"].as_array().into_iter().flatten() {
            let res = text(&d["_spdisplays_resolution"]);
            let res = if res.is_empty() {
                text(&d["_spdisplays_pixels"])
            } else {
                res
            };
            screens.row(text(&d["_name"]), res);
        }
        if !screens.rows.is_empty() {
            out.push(screens);
        }
    }

    let mut npu = Section::stable("Neural Engine (NPU)");
    let dump = output("/usr/sbin/ioreg", &["-r", "-c", "H11ANEIn", "-w0"]);
    if let Some(cores) = ane_property(&dump, "ANEDevicePropertyNumANECores") {
        npu.row("Name", "Apple Neural Engine");
        npu.row("Cores", cores);
        npu.row(
            "Architecture",
            ane_property(&dump, "ANEDevicePropertyTypeANEArchitectureTypeStr").unwrap_or_default(),
        );
    } else {
        npu.row("Status", "No NPU found on this Mac");
    }
    out.push(npu);
    out
}

/// Battery and drive health.
pub fn health(facts: &mut Facts) -> Vec<Section> {
    let data = profile(&["SPPowerDataType", "SPNVMeDataType", "SPSerialATADataType"]);
    let mut out = vec![security(facts)];
    out.extend(charger(facts, &data["SPPowerDataType"]));

    for item in data["SPPowerDataType"].as_array().into_iter().flatten() {
        let info = &item["sppower_battery_health_info"];
        if info.is_object() {
            let mut s = Section::new("Battery health");
            let max = text(&info["sppower_battery_health_maximum_capacity"]);
            facts.battery_capacity_pct = max.trim_end_matches('%').parse().ok();
            s.row("Maximum capacity", max);
            s.row("Condition", text(&info["sppower_battery_health"]));
            s.row("Charge cycles", text(&info["sppower_battery_cycle_count"]));
            let charge = &item["sppower_battery_charge_info"];
            s.row("Charge now", text(&charge["sppower_battery_state_of_charge"]));
            s.row("Charging", text(&charge["sppower_battery_is_charging"]));
            out.push(s);
        }
    }
    out.push(upgrade_advice());

    for key in ["SPNVMeDataType", "SPSerialATADataType"] {
        for bus in data[key].as_array().into_iter().flatten() {
            for drive in bus["_items"].as_array().into_iter().flatten() {
                let name = text(&drive["_name"]);
                let smart = text(&drive["smart_status"]);
                if smart.is_empty() {
                    continue;
                }
                if smart != "Verified" {
                    facts.failing_drives.push(name.clone());
                }
                let mut s = Section::new(format!("Drive health: {name}"));
                s.row("SMART status", smart);
                s.row("Capacity", text(&drive["size"]));
                s.row("TRIM", text(&drive["spnvme_trim_support"]));
                out.push(s);
            }
        }
    }
    out
}

// --- Fans, read from the System Management Controller ---

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Version {
    major: u8,
    minor: u8,
    build: u8,
    reserved: u8,
    release: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PLimit {
    version: u16,
    length: u16,
    cpu: u32,
    gpu: u32,
    mem: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct KeyInfo {
    size: u32,
    kind: u32,
    attributes: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct KeyData {
    key: u32,
    version: Version,
    p_limit: PLimit,
    info: KeyInfo,
    result: u8,
    status: u8,
    command: u8,
    data32: u32,
    bytes: [u8; 32],
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    static mach_task_self_: u32;
    fn IOServiceMatching(name: *const std::ffi::c_char) -> *mut std::ffi::c_void;
    fn IOServiceGetMatchingService(port: u32, matching: *mut std::ffi::c_void) -> u32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, connection: *mut u32) -> i32;
    fn IOServiceClose(connection: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOConnectCallStructMethod(
        connection: u32,
        selector: u32,
        input: *const KeyData,
        input_size: usize,
        output: *mut KeyData,
        output_size: *mut usize,
    ) -> i32;
}

struct Smc(u32);

impl Smc {
    fn open() -> Option<Smc> {
        // SAFETY: the name is a NUL-terminated literal; IOServiceGetMatchingService consumes the dictionary,
        // and the service handle is released right after opening.
        unsafe {
            let service = IOServiceGetMatchingService(0, IOServiceMatching(c"AppleSMC".as_ptr()));
            if service == 0 {
                return None;
            }
            let mut connection = 0;
            let status = IOServiceOpen(service, mach_task_self_, 0, &mut connection);
            IOObjectRelease(service);
            (status == 0).then_some(Smc(connection))
        }
    }

    fn call(&self, input: &KeyData) -> Option<KeyData> {
        let mut out = KeyData::default();
        let mut size = std::mem::size_of::<KeyData>();
        // SAFETY: input and out are valid KeyData values and `size` is the size of `out`.
        let status =
            unsafe { IOConnectCallStructMethod(self.0, 2, input, std::mem::size_of::<KeyData>(), &mut out, &mut size) };
        (status == 0 && out.result == 0).then_some(out)
    }

    fn read(&self, key: &str) -> Option<f32> {
        let mut input = KeyData {
            key: u32::from_be_bytes(key.as_bytes().try_into().ok()?),
            command: 9,
            ..Default::default()
        };
        let info = self.call(&input)?.info;
        input.info.size = info.size;
        input.command = 5;
        let b = self.call(&input)?.bytes;
        decode(&info.kind.to_be_bytes(), &b)
    }
}

impl Drop for Smc {
    fn drop(&mut self) {
        // SAFETY: the connection was opened by `open` and is closed once.
        unsafe { IOServiceClose(self.0) };
    }
}

/// Apple silicon reports floats, Intel Macs report fixed point.
fn decode(kind: &[u8; 4], b: &[u8; 32]) -> Option<f32> {
    match kind {
        b"flt " => Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        b"fpe2" => Some(u16::from_be_bytes([b[0], b[1]]) as f32 / 4.0),
        b"ui8 " => Some(b[0] as f32),
        _ => None,
    }
}

/// (name, current rpm, maximum rpm)
pub fn fans() -> Vec<(String, f32, Option<f32>)> {
    let Some(smc) = Smc::open() else { return Vec::new() };
    let count = smc.read("FNum").unwrap_or(0.0) as u8;
    (0..count.min(10))
        .filter_map(|i| {
            Some((
                format!("Fan {}", i + 1),
                smc.read(&format!("F{i}Ac"))?,
                smc.read(&format!("F{i}Mx")),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smc_layout_and_decoding() {
        assert_eq!(std::mem::size_of::<KeyData>(), 80);
        let mut b = [0u8; 32];
        b[..4].copy_from_slice(&1200.0f32.to_le_bytes());
        assert_eq!(decode(b"flt ", &b), Some(1200.0));
        b[..2].copy_from_slice(&(4800u16).to_be_bytes());
        assert_eq!(decode(b"fpe2", &b), Some(1200.0));
    }

    #[test]
    fn reads_signed_current() {
        let dump = r#"  "Amperage" = 18446744073709550716
  "ExternalConnected" = Yes"#;
        assert_eq!(ioreg_number(dump, "Amperage"), Some(-900));
        assert_eq!(ioreg_number(r#""Amperage" = 250"#, "Amperage"), Some(250));
    }

    #[test]
    fn labels_and_ane_parsing() {
        assert_eq!(label("sppower_battery_cycle_count"), "Battery cycle count");
        assert_eq!(label("USBDeviceKeyVendorName"), "Vendor Name");
        let dump = r#""DeviceProperties" = {"ANEDevicePropertyNumANECores"=16,"ANEDevicePropertyTypeANEArchitectureTypeStr"="h13g"}"#;
        assert_eq!(
            ane_property(dump, "ANEDevicePropertyNumANECores").as_deref(),
            Some("16")
        );
        assert_eq!(
            ane_property(dump, "ANEDevicePropertyTypeANEArchitectureTypeStr").as_deref(),
            Some("h13g")
        );
    }

    #[test]
    fn walk_splits_nested_devices() {
        let v: Value =
            serde_json::from_str(r#"{"device_connected":[{"Someone's Pods":{"device_address":"aa"}}]}"#).unwrap();
        let mut out = Vec::new();
        walk("Bluetooth", "", &v, false, &mut out);
        assert_eq!(out[0].title, "Bluetooth device: Someone's Pods");
        assert!(!crate::data::report(&out, true).contains("Someone"));
    }
}
