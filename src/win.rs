//! Windows collector: WMI for the inventory, NVML for NVIDIA sensors.
//!
//! Windows has no general API for CPU temperature or fan speed without a kernel driver.
//! We ship no driver, so those show only where Windows or the GPU driver exposes them.

use crate::data::{bytes, Facts, Section};
use nvml_wrapper::{enum_wrappers::device::TemperatureSensor, Nvml};
use std::collections::HashMap;
use wmi::{Variant, WMIConnection};

type Row = HashMap<String, Variant>;

fn query(namespace: &str, sql: &str) -> Vec<Row> {
    // Each call opens its own connection: COM is per thread and collectors run on several.
    let connection = if namespace.is_empty() {
        WMIConnection::new()
    } else {
        WMIConnection::with_namespace_path(namespace)
    };
    connection.and_then(|c| c.raw_query(sql)).unwrap_or_default()
}

fn text(v: Option<&Variant>) -> String {
    match v {
        Some(Variant::String(s)) => s.trim().to_string(),
        Some(Variant::Bool(b)) => if *b { "Yes" } else { "No" }.to_string(),
        Some(Variant::Array(a)) => a
            .iter()
            .map(|x| text(Some(x)))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        _ => number(v).map(|n| n.to_string()).unwrap_or_default(),
    }
}

fn number(v: Option<&Variant>) -> Option<u64> {
    Some(match v? {
        Variant::UI1(n) => *n as u64,
        Variant::UI2(n) => *n as u64,
        Variant::UI4(n) => *n as u64,
        Variant::UI8(n) => *n,
        Variant::I1(n) => u64::try_from(*n).ok()?,
        Variant::I2(n) => u64::try_from(*n).ok()?,
        Variant::I4(n) => u64::try_from(*n).ok()?,
        Variant::I8(n) => u64::try_from(*n).ok()?,
        // WMI returns 64-bit integers as strings.
        Variant::String(s) => s.parse().ok()?,
        _ => return None,
    })
}

#[derive(Clone, Copy)]
enum As {
    Text,
    Bytes,
    Kib,
    Mhz,
    Mts,
}

struct Spec {
    title: &'static str,
    namespace: &'static str,
    class: &'static str,
    filter: &'static str,
    /// Field used to name each card when there are several.
    name: &'static str,
    stable: bool,
    fields: &'static [(&'static str, &'static str, As)],
}

fn sections(spec: &Spec) -> Vec<Section> {
    let columns: Vec<&str> = std::iter::once(spec.name)
        .chain(spec.fields.iter().map(|f| f.0))
        .filter(|c| !c.is_empty())
        .collect();
    let sql = format!("SELECT {} FROM {} {}", columns.join(", "), spec.class, spec.filter);
    query(spec.namespace, &sql)
        .iter()
        .filter_map(|r| {
            let name = text(r.get(spec.name));
            let title = if name.is_empty() {
                spec.title.to_string()
            } else {
                format!("{}: {name}", spec.title)
            };
            let mut s = Section {
                title,
                stable: spec.stable,
                ..Default::default()
            };
            for (field, label, kind) in spec.fields {
                let v = r.get(*field);
                let value = match (kind, number(v)) {
                    (As::Text, _) => text(v),
                    (_, None | Some(0)) => String::new(),
                    (As::Bytes, Some(n)) => bytes(n),
                    (As::Kib, Some(n)) => bytes(n * 1024),
                    (As::Mhz, Some(n)) => format!("{n} MHz"),
                    (As::Mts, Some(n)) => format!("{n} MT/s"),
                };
                s.row(*label, value);
            }
            (!s.rows.is_empty()).then_some(s)
        })
        .collect()
}

use As::*;

macro_rules! spec {
    ($title:expr, $class:expr, $filter:expr, $name:expr, $stable:expr, $fields:expr) => {
        Spec {
            title: $title,
            namespace: "",
            class: $class,
            filter: $filter,
            name: $name,
            stable: $stable,
            fields: $fields,
        }
    };
}

const OVERVIEW: &[Spec] = &[
    spec!(
        "Computer",
        "Win32_ComputerSystem",
        "",
        "",
        true,
        &[
            ("Manufacturer", "Manufacturer", Text),
            ("Model", "Model", Text),
            ("SystemFamily", "Family", Text)
        ]
    ),
    spec!(
        "Operating system details",
        "Win32_OperatingSystem",
        "",
        "",
        false,
        &[
            ("Caption", "Edition", Text),
            ("Version", "Version", Text),
            ("BuildNumber", "Build", Text),
            ("OSArchitecture", "Architecture", Text)
        ]
    ),
    spec!(
        "Processor details",
        "Win32_Processor",
        "",
        "",
        true,
        &[
            ("Name", "Name", Text),
            ("NumberOfCores", "Cores", Text),
            ("NumberOfLogicalProcessors", "Threads", Text),
            ("MaxClockSpeed", "Base clock", Mhz),
            ("L2CacheSize", "L2 cache", Kib),
            ("L3CacheSize", "L3 cache", Kib),
            ("SocketDesignation", "Socket", Text),
            ("VirtualizationFirmwareEnabled", "Virtualisation on", Text)
        ]
    ),
    spec!(
        "Graphics (GPU)",
        "Win32_VideoController",
        "",
        "",
        true,
        &[
            ("Name", "Name", Text),
            ("DriverVersion", "Driver version", Text),
            ("CurrentHorizontalResolution", "Width", Text),
            ("CurrentVerticalResolution", "Height", Text),
            ("CurrentRefreshRate", "Refresh rate (Hz)", Text)
        ]
    ),
];

const HARDWARE: &[Spec] = &[
    spec!(
        "Motherboard",
        "Win32_BaseBoard",
        "",
        "",
        true,
        &[
            ("Manufacturer", "Manufacturer", Text),
            ("Product", "Model", Text),
            ("Version", "Version", Text),
            ("SerialNumber", "Serial number", Text)
        ]
    ),
    spec!(
        "BIOS / firmware",
        "Win32_BIOS",
        "",
        "",
        true,
        &[
            ("Manufacturer", "Manufacturer", Text),
            ("SMBIOSBIOSVersion", "Version", Text),
            ("SerialNumber", "Serial number", Text)
        ]
    ),
    spec!(
        "Memory module",
        "Win32_PhysicalMemory",
        "",
        "DeviceLocator",
        true,
        &[
            ("Capacity", "Capacity", Bytes),
            ("Speed", "Speed", Mts),
            ("Manufacturer", "Manufacturer", Text),
            ("PartNumber", "Part number", Text),
            ("SerialNumber", "Serial number", Text)
        ]
    ),
    spec!(
        "Drive",
        "Win32_DiskDrive",
        "",
        "Model",
        true,
        &[
            ("Size", "Capacity", Bytes),
            ("InterfaceType", "Interface", Text),
            ("FirmwareRevision", "Firmware", Text),
            ("SerialNumber", "Serial number", Text)
        ]
    ),
    spec!(
        "Monitor",
        "Win32_DesktopMonitor",
        "",
        "Name",
        false,
        &[
            ("MonitorManufacturer", "Manufacturer", Text),
            ("Status", "Status", Text)
        ]
    ),
    spec!(
        "Audio",
        "Win32_SoundDevice",
        "",
        "Name",
        false,
        &[("Manufacturer", "Manufacturer", Text), ("Status", "Status", Text)]
    ),
    spec!(
        "Network adapter",
        "Win32_NetworkAdapter",
        "WHERE PhysicalAdapter = TRUE",
        "Name",
        false,
        &[
            ("Manufacturer", "Manufacturer", Text),
            ("MACAddress", "MAC address", Text),
            ("NetConnectionID", "Connection", Text)
        ]
    ),
    spec!(
        "USB",
        "Win32_PnPEntity",
        "WHERE PNPClass = 'USB'",
        "Name",
        false,
        &[("Manufacturer", "Manufacturer", Text), ("Status", "Status", Text)]
    ),
    spec!(
        "Camera",
        "Win32_PnPEntity",
        "WHERE PNPClass = 'Camera'",
        "Name",
        false,
        &[("Manufacturer", "Manufacturer", Text), ("Status", "Status", Text)]
    ),
    spec!(
        "Bluetooth device",
        "Win32_PnPEntity",
        "WHERE PNPClass = 'Bluetooth'",
        "Name",
        false,
        &[("Manufacturer", "Manufacturer", Text), ("Status", "Status", Text)]
    ),
    spec!(
        "Keyboard",
        "Win32_Keyboard",
        "",
        "Name",
        false,
        &[("Description", "Description", Text)]
    ),
    spec!(
        "Mouse or touchpad",
        "Win32_PointingDevice",
        "",
        "Name",
        false,
        &[("Manufacturer", "Manufacturer", Text)]
    ),
];

pub fn overview(facts: &mut Facts) -> Vec<Section> {
    let mut out: Vec<Section> = OVERVIEW.iter().flat_map(sections).collect();

    // Win32_VideoController caps video memory at 4 GB, so ask the NVIDIA driver.
    if let Ok(nvml) = Nvml::init() {
        for i in 0..nvml.device_count().unwrap_or(0) {
            let Ok(gpu) = nvml.device_by_index(i) else { continue };
            let Ok(memory) = gpu.memory_info() else { continue };
            facts.vram = Some(facts.vram.unwrap_or(0).max(memory.total));
            let mut s = Section::stable("NVIDIA graphics memory");
            s.row("Name", gpu.name().unwrap_or_default());
            s.row("Video memory", bytes(memory.total));
            out.push(s);
        }
    }

    let mut npu = Section::stable("Neural processor (NPU)");
    for r in query(
        "",
        "SELECT Name, Manufacturer FROM Win32_PnPEntity WHERE PNPClass = 'ComputeAccelerator'",
    ) {
        npu.row("Name", text(r.get("Name")));
        npu.row("Manufacturer", text(r.get("Manufacturer")));
    }
    if npu.rows.is_empty() {
        npu.row("Status", "No NPU reported by Windows");
    }
    out.push(npu);
    out
}

pub fn hardware() -> Vec<Section> {
    HARDWARE.iter().flat_map(sections).collect()
}

pub fn health(facts: &mut Facts) -> Vec<Section> {
    let mut out = Vec::new();

    let first = |class: &str, field: &str| {
        number(
            query("root\\wmi", &format!("SELECT {field} FROM {class}"))
                .first()
                .and_then(|r| r.get(field)),
        )
    };
    let design = first("BatteryStaticData", "DesignedCapacity");
    let full = first("BatteryFullChargedCapacity", "FullChargedCapacity");
    let cycles = first("BatteryCycleCount", "CycleCount");
    let mut battery = Section::new("Battery health");
    if let (Some(design @ 1..), Some(full)) = (design, full) {
        let pct = (full * 100 / design).min(100) as u32;
        facts.battery_capacity_pct = Some(pct);
        battery.row("Maximum capacity", format!("{pct}%"));
        battery.row("Design capacity", format!("{design} mWh"));
        battery.row("Full charge capacity", format!("{full} mWh"));
    }
    if let Some(c @ 1..) = cycles {
        battery.row("Charge cycles", c.to_string());
    }
    if !battery.rows.is_empty() {
        out.push(battery);
    }

    for r in query(
        "root\\Microsoft\\Windows\\Storage",
        "SELECT FriendlyName, HealthStatus, Size FROM MSFT_PhysicalDisk",
    ) {
        let name = text(r.get("FriendlyName"));
        let status = match number(r.get("HealthStatus")) {
            Some(0) => "Healthy",
            Some(1) => "Warning",
            Some(2) => "Unhealthy",
            _ => continue,
        };
        if status != "Healthy" {
            facts.failing_drives.push(name.clone());
        }
        let mut s = Section::new(format!("Drive health: {name}"));
        s.row("Status", status);
        s.row("Capacity", number(r.get("Size")).map(bytes).unwrap_or_default());
        out.push(s);
    }
    out
}

/// Temperatures (°C) from ACPI thermal zones and the NVIDIA driver.
pub fn temps(wmi: Option<&WMIConnection>, nvml: Option<&Nvml>) -> Vec<(String, f32)> {
    let mut out = Vec::new();
    let zones: Vec<Row> = wmi
        .and_then(|c| {
            c.raw_query(
                "SELECT Name, HighPrecisionTemperature FROM Win32_PerfFormattedData_Counters_ThermalZoneInformation",
            )
            .ok()
        })
        .unwrap_or_default();
    for r in zones {
        // Tenths of a kelvin.
        if let Some(t @ 2733..) = number(r.get("HighPrecisionTemperature")) {
            out.push((
                format!("Thermal zone {}", text(r.get("Name"))),
                t as f32 / 10.0 - 273.15,
            ));
        }
    }
    if let Some(nvml) = nvml {
        for i in 0..nvml.device_count().unwrap_or(0) {
            if let Ok(gpu) = nvml.device_by_index(i) {
                if let Ok(t) = gpu.temperature(TemperatureSensor::Gpu) {
                    out.push((format!("GPU {}", gpu.name().unwrap_or_default()), t as f32));
                }
            }
        }
    }
    out
}

/// GPU fan (percent) and power draw from the NVIDIA driver.
pub fn gpu_readings(nvml: Option<&Nvml>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(nvml) = nvml else { return out };
    for i in 0..nvml.device_count().unwrap_or(0) {
        let Ok(gpu) = nvml.device_by_index(i) else { continue };
        let name = gpu.name().unwrap_or_default();
        if let Ok(f) = gpu.fan_speed(0) {
            out.push((format!("{name} fan"), format!("{f}%")));
        }
        if let Ok(w) = gpu.power_usage() {
            out.push((format!("{name} power"), format!("{:.0} W", w as f32 / 1000.0)));
        }
        if let Ok(u) = gpu.utilization_rates() {
            out.push((format!("{name} load"), format!("{}%", u.gpu)));
        }
    }
    out
}
