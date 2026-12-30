//! Windows collector: WMI for the inventory, NVML for NVIDIA sensors.
//!
//! Windows has no general API for CPU temperature or fan speed without a kernel driver.
//! We ship no driver, so those show only where Windows or the GPU driver exposes them.

use crate::data::{bytes, Facts, Section};
use nvml_wrapper::{enum_wrappers::device::TemperatureSensor, Nvml};
use std::collections::HashMap;
use std::ffi::c_void;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE};
use windows_sys::Win32::NetworkManagement::WiFi::{
    wlan_intf_opcode_channel_number, wlan_intf_opcode_current_connection, WLAN_CONNECTION_ATTRIBUTES,
    WLAN_INTERFACE_INFO, WLAN_INTERFACE_INFO_LIST, WLAN_INTF_OPCODE, WLAN_OPCODE_VALUE_TYPE,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
use windows_sys::Win32::System::TpmBaseServices::Tbsi_GetDeviceInfo;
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
    let mut out: Vec<Section> = HARDWARE.iter().flat_map(sections).collect();
    out.extend(wifi());
    out
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// A DWORD under HKEY_LOCAL_MACHINE.
fn registry(key: &str, value: &str) -> Option<u32> {
    let (key, value) = (wide(key), wide(value));
    let mut data = 0u32;
    let mut size = 4u32;
    // SAFETY: both names are NUL-terminated and `data` holds the 4 bytes `size` announces.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    (status == 0).then_some(data)
}

fn tpm_version() -> Option<&'static str> {
    // TPM_DEVICE_INFO: structure version, TPM version, interface type, revision.
    let mut info = [1u32, 0, 0, 0];
    // SAFETY: the buffer is the size passed.
    let status = unsafe { Tbsi_GetDeviceInfo(16, info.as_mut_ptr().cast()) };
    match (status, info[1]) {
        (0, 1) => Some("1.2"),
        (0, 2) => Some("2.0"),
        _ => None,
    }
}

/// The Explorer property is readable without administrator rights, unlike the BitLocker WMI class.
fn bitlocker() -> Option<bool> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot")?;
    let powershell = std::path::Path::new(&root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let out = std::process::Command::new(powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg("(New-Object -ComObject Shell.Application).NameSpace('C:').Self.ExtendedProperty('System.Volume.BitLockerProtection')")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "1" | "3" | "6" => Some(true),
        "2" | "4" | "5" => Some(false),
        _ => None,
    }
}

fn security(facts: &mut Facts) -> Section {
    let mut s = Section::new("Security");
    let mut switch = |s: &mut Section, name: &str, state: Option<bool>| {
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
    };
    switch(&mut s, "Disk encryption (BitLocker, drive C:)", bitlocker());
    let profiles: Vec<Option<u32>> = ["DomainProfile", "StandardProfile", "PublicProfile"]
        .iter()
        .map(|p| {
            let key = format!("SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy\\{p}");
            registry(&key, "EnableFirewall")
        })
        .collect();
    let firewall = profiles
        .iter()
        .all(Option::is_some)
        .then(|| profiles.iter().all(|p| *p == Some(1)));
    switch(&mut s, "Windows Firewall", firewall);
    let secure_boot = registry(
        "SYSTEM\\CurrentControlSet\\Control\\SecureBoot\\State",
        "UEFISecureBootEnabled",
    );
    switch(&mut s, "Secure Boot", secure_boot.map(|v| v == 1));
    s.row("TPM", tpm_version().unwrap_or("Not found or could not read"));
    for r in query("root\\SecurityCenter2", "SELECT displayName FROM AntiVirusProduct") {
        s.row("Antivirus", text(r.get("displayName")));
    }
    s
}

fn charger(facts: &mut Facts) -> Option<Section> {
    let rows = query("root\\wmi", "SELECT PowerOnline, Discharging FROM BatteryStatus");
    let flag = |name: &str| rows.iter().any(|r| matches!(r.get(name), Some(Variant::Bool(true))));
    if rows.is_empty() {
        return None;
    }
    let (plugged_in, discharging) = (flag("PowerOnline"), flag("Discharging"));
    facts.draining_on_power = plugged_in && discharging;
    let mut s = Section::new("Charger");
    s.row("Plugged in", if plugged_in { "Yes" } else { "No" });
    let verdict = match (plugged_in, discharging) {
        (true, true) => "Battery draining: weak charger, or a charge limit",
        (true, false) => "Keeping up",
        _ => "Running on battery",
    };
    s.row("Right now", verdict);
    Some(s)
}

fn upgrade_advice() -> Section {
    let arrays = query(
        "",
        "SELECT MemoryDevices, MaxCapacity, MaxCapacityEx FROM Win32_PhysicalMemoryArray WHERE Use = 3",
    );
    let slots = arrays.iter().filter_map(|r| number(r.get("MemoryDevices"))).sum();
    // Both fields are in kilobytes; the older one cannot hold large values.
    let maximum: u64 = arrays
        .iter()
        .filter_map(|r| {
            number(r.get("MaxCapacityEx"))
                .filter(|n| *n > 0)
                .or_else(|| number(r.get("MaxCapacity")))
        })
        .sum();
    let modules = query("", "SELECT Capacity FROM Win32_PhysicalMemory");
    let installed = modules.iter().filter_map(|r| number(r.get("Capacity"))).sum();
    crate::data::memory_upgrade(slots, modules.len() as u64, installed, maximum * 1024)
}

/// `wlanapi.dll` is missing where Wi-Fi support is not installed (Windows Server), so it is loaded only when
/// present: a normal import would stop the whole app from starting there.
struct Wlan {
    open: unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut HANDLE) -> u32,
    interfaces: unsafe extern "system" fn(HANDLE, *const c_void, *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32,
    query: unsafe extern "system" fn(
        HANDLE,
        *const GUID,
        WLAN_INTF_OPCODE,
        *const c_void,
        *mut u32,
        *mut *mut c_void,
        *mut WLAN_OPCODE_VALUE_TYPE,
    ) -> u32,
    free: unsafe extern "system" fn(*const c_void),
    close: unsafe extern "system" fn(HANDLE, *const c_void) -> u32,
}

impl Wlan {
    // Each target type is the struct field it fills.
    #[allow(clippy::missing_transmute_annotations)]
    fn load() -> Option<Self> {
        let name = wide("wlanapi.dll");
        // SAFETY: a system library from System32; each pointer is used with its documented signature.
        unsafe {
            let dll = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if dll.is_null() {
                return None;
            }
            macro_rules! symbol {
                ($name:literal) => {
                    std::mem::transmute(GetProcAddress(dll, $name.as_ptr().cast())?)
                };
            }
            Some(Wlan {
                open: symbol!(c"WlanOpenHandle"),
                interfaces: symbol!(c"WlanEnumInterfaces"),
                query: symbol!(c"WlanQueryInterface"),
                free: symbol!(c"WlanFreeMemory"),
                close: symbol!(c"WlanCloseHandle"),
            })
        }
    }
}

/// Drives are listed with how they are attached, which decides whether they can be swapped.
fn drive_rows(s: &mut Section) {
    let disks = query(
        "root\\Microsoft\\Windows\\Storage",
        "SELECT FriendlyName, BusType FROM MSFT_PhysicalDisk",
    );
    for disk in disks {
        let advice = match number(disk.get("BusType")) {
            Some(7) => "External (USB)",
            Some(11) => "SATA: usually replaceable",
            Some(17) => "NVMe: replaceable unless soldered",
            Some(12 | 13) => "Built-in flash: usually not replaceable",
            _ => "Check the maker's manual",
        };
        s.row(text(disk.get("FriendlyName")), advice);
    }
}

/// The connected network, from the Windows WLAN service.
fn wifi() -> Vec<Section> {
    let mut out = Vec::new();
    let Some(wlan) = Wlan::load() else { return out };
    let (mut version, mut handle) = (0, std::ptr::null_mut());
    // SAFETY: the out-pointers are valid; the handle is closed below.
    if unsafe { (wlan.open)(2, std::ptr::null(), &mut version, &mut handle) } != 0 {
        return out;
    }
    let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    // SAFETY: on success `list` points to `dwNumberOfItems` entries until WlanFreeMemory.
    unsafe {
        if (wlan.interfaces)(handle, std::ptr::null(), &mut list) == 0 {
            let first = std::ptr::addr_of!((*list).InterfaceInfo) as *const WLAN_INTERFACE_INFO;
            for i in 0..(*list).dwNumberOfItems as usize {
                let guid = &(*first.add(i)).InterfaceGuid;
                out.extend(connection(&wlan, handle, guid));
            }
            (wlan.free)(list.cast());
        }
        (wlan.close)(handle, std::ptr::null());
    }
    out
}

/// # Safety
/// `handle` must be an open WLAN client handle and `guid` one of its interfaces.
unsafe fn connection(wlan: &Wlan, handle: HANDLE, guid: *const GUID) -> Option<Section> {
    let (mut size, mut data) = (0u32, std::ptr::null_mut::<c_void>());
    let mut s = Section::new("Wi-Fi connection");
    let status = (wlan.query)(
        handle,
        guid,
        wlan_intf_opcode_current_connection,
        std::ptr::null(),
        &mut size,
        &mut data,
        std::ptr::null_mut(),
    );
    if status == ERROR_ACCESS_DENIED {
        s.row(
            "Status",
            "Windows blocks this until Location access is switched on in Settings.",
        );
        return Some(s);
    }
    if status != 0 || (size as usize) < std::mem::size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
        return None;
    }
    let attributes = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
    let link = &attributes.wlanAssociationAttributes;
    let phy = match link.dot11PhyType {
        4 => "802.11a",
        5 => "802.11b",
        6 => "802.11g",
        7 => "802.11n",
        8 => "802.11ac",
        10 => "802.11ax",
        11 => "802.11be",
        _ => "",
    };
    s.row("Generation", crate::data::wifi_generation(phy));
    s.row("Standard", phy);
    let ssid = &link.dot11Ssid;
    let length = (ssid.uSSIDLength as usize).min(ssid.ucSSID.len());
    s.row("Network name (SSID)", String::from_utf8_lossy(&ssid.ucSSID[..length]));
    s.row("Signal quality", format!("{}%", link.wlanSignalQuality));
    s.row("Receive speed", format!("{} Mbit/s", link.ulRxRate / 1000));
    s.row("Send speed", format!("{} Mbit/s", link.ulTxRate / 1000));
    s.row(
        "Encrypted",
        if attributes.wlanSecurityAttributes.bSecurityEnabled != 0 {
            "Yes"
        } else {
            "No"
        },
    );
    (wlan.free)(data);

    let (mut size, mut data) = (0u32, std::ptr::null_mut::<c_void>());
    let status = (wlan.query)(
        handle,
        guid,
        wlan_intf_opcode_channel_number,
        std::ptr::null(),
        &mut size,
        &mut data,
        std::ptr::null_mut(),
    );
    if status == 0 {
        s.row("Channel", (*(data as *const u32)).to_string());
        (wlan.free)(data);
    }
    Some(s)
}

pub fn health(facts: &mut Facts) -> Vec<Section> {
    let mut out = vec![security(facts)];
    out.extend(charger(facts));
    let mut advice = upgrade_advice();
    drive_rows(&mut advice);
    out.push(advice);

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
