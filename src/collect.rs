//! What the tabs show: the cross-platform parts, plus calls into the platform collector.

use crate::data::{bytes, duration, Facts, Section};
#[cfg(target_os = "macos")]
use crate::mac as platform;
#[cfg(windows)]
use crate::win as platform;
use sysinfo::{Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, RefreshKind, System};

/// CPU and memory only: listing every process would slow the start for nothing we show.
fn system() -> Result<System, sysinfo::Error> {
    System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::everything())
            .with_memory(MemoryRefreshKind::everything()),
    )
}

/// Everything on the Overview tab.
pub fn overview() -> (Vec<Section>, Facts) {
    let mut facts = Facts::default();
    let sys = system().ok();
    if let Some(sys) = &sys {
        facts.ram = sys.total_memory();
        facts.ram_used = sys.used_memory();
        facts.swap_used = sys.used_swap();
    }
    facts.uptime_secs = System::uptime().unwrap_or(0);

    let mut os = Section::new("Operating system");
    os.row("Name", System::long_os_version().unwrap_or_default());
    os.row("Kernel", System::kernel_version().unwrap_or_default());
    os.row("Architecture", System::cpu_arch());
    os.row("Host name", System::host_name().unwrap_or_default());
    os.row("Uptime", duration(facts.uptime_secs));

    let mut cpu = Section::stable("Processor (CPU)");
    let cpus = sys.as_ref().map(|s| s.cpus()).unwrap_or_default();
    if let Some(c) = cpus.first() {
        cpu.row("Name", c.brand());
        cpu.row("Vendor", c.vendor_id());
    }
    if let Ok(n) = System::physical_core_count() {
        cpu.row("Physical cores", n.to_string());
    }
    if !cpus.is_empty() {
        cpu.row("Logical cores", cpus.len().to_string());
    }

    let mut memory = Section::stable("Memory (RAM)");
    memory.row("Installed", bytes(facts.ram));

    let mut storage = Section::new("Storage volumes");
    for d in Disks::new_with_refreshed_list().ok().iter().flatten() {
        let mount = d.mount_point().to_string_lossy().into_owned();
        let system = if cfg!(windows) {
            mount.eq_ignore_ascii_case("C:\\")
        } else {
            mount == "/"
        };
        if system {
            facts.disk_total = d.total_space();
            facts.disk_free = d.available_space();
        }
        // macOS mounts several internal helper volumes on the same disk.
        if mount.starts_with("/System/Volumes") {
            continue;
        }
        storage.row(
            mount,
            format!(
                "{} free of {} ({}, {:?})",
                bytes(d.available_space()),
                bytes(d.total_space()),
                d.file_system().to_string_lossy(),
                d.kind()
            ),
        );
    }

    // Computer, what runs on it, the chips, then memory and storage.
    let mut out = platform::overview(&mut facts);
    let at = out.len().min(1);
    out.splice(at..at, [os, cpu]);
    out.extend([memory, storage]);
    (out, facts)
}

pub fn hardware() -> Vec<Section> {
    platform::hardware()
}

pub fn health(facts: &mut Facts) -> Vec<Section> {
    platform::health(facts)
}

/// Live readings. Holds the handles so each refresh is cheap.
pub struct Sensors {
    sys: Option<System>,
    components: Option<Components>,
    networks: Option<Networks>,
    #[cfg(windows)]
    nvml: Option<nvml_wrapper::Nvml>,
    #[cfg(windows)]
    wmi: Option<wmi::WMIConnection>,
}

/// One live value; `value` feeds the graph.
#[derive(Clone)]
pub struct Reading {
    pub group: &'static str,
    pub name: String,
    pub shown: String,
    pub value: f32,
}

fn reading(group: &'static str, name: impl Into<String>, value: f32, shown: String) -> Reading {
    Reading {
        group,
        name: name.into(),
        shown,
        value,
    }
}

impl Sensors {
    pub fn new() -> Self {
        Sensors {
            sys: system().ok(),
            components: Components::new_with_refreshed_list().ok(),
            networks: Networks::new_with_refreshed_list().ok(),
            #[cfg(windows)]
            nvml: nvml_wrapper::Nvml::init().ok(),
            #[cfg(windows)]
            wmi: wmi::WMIConnection::new().ok(),
        }
    }

    /// `seconds` is the time since the previous call, used for network rates.
    pub fn read(&mut self, seconds: f32) -> Vec<Reading> {
        let mut out = Vec::new();

        let mut temps: Vec<(String, f32)> = Vec::new();
        if let Some(components) = &mut self.components {
            components.refresh(false);
            for c in components.iter() {
                if let Some(t) = c.temperature().filter(|t| *t > 0.0 && *t < 150.0) {
                    temps.push((c.label().to_string(), t));
                }
            }
        }
        #[cfg(windows)]
        temps.extend(platform::temps(self.wmi.as_ref(), self.nvml.as_ref()));
        temps.sort_by(|a, b| a.0.cmp(&b.0));
        temps.dedup_by(|a, b| a.0 == b.0);
        // Apple silicon names its sensors after the power chip's channels.
        temps.retain(|t| t.0 != "PMU tcal");
        let die: Vec<f32> = temps
            .iter()
            .filter(|t| t.0.starts_with("PMU tdie"))
            .map(|t| t.1)
            .collect();
        if !die.is_empty() {
            let hottest = die.iter().copied().fold(f32::MIN, f32::max);
            let average = die.iter().sum::<f32>() / die.len() as f32;
            temps.insert(0, ("Chip, hottest point".to_string(), hottest));
            temps.insert(1, ("Chip, average".to_string(), average));
        }
        for (name, t) in temps {
            let name = match name.as_str() {
                "gas gauge battery" => "Battery".to_string(),
                "NAND CH0 temp" => "SSD".to_string(),
                _ => name,
            };
            out.push(reading("Temperatures", name, t, format!("{t:.1} °C")));
        }

        #[cfg(target_os = "macos")]
        for (name, rpm, max) in platform::fans() {
            let max = max.map(|m| format!(" of {m:.0}")).unwrap_or_default();
            out.push(reading("Fans", name, rpm, format!("{rpm:.0}{max} RPM")));
        }
        #[cfg(windows)]
        for (name, shown) in platform::gpu_readings(self.nvml.as_ref()) {
            let value = shown
                .split([' ', '%'])
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0);
            out.push(reading("Graphics", name, value, shown));
        }

        if let Some(sys) = &mut self.sys {
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            let total = sys.global_cpu_usage();
            out.push(reading("CPU load", "All cores", total, format!("{total:.0}%")));
            for (i, c) in sys.cpus().iter().enumerate() {
                let u = c.usage();
                out.push(reading("CPU load", format!("Core {}", i + 1), u, format!("{u:.0}%")));
            }
            let used = sys.used_memory();
            out.push(reading(
                "Memory",
                "In use",
                used as f32,
                format!("{} of {}", bytes(used), bytes(sys.total_memory())),
            ));
            let swap = sys.used_swap();
            out.push(reading("Memory", "Swap", swap as f32, bytes(swap)));
        }

        if let Some(networks) = &mut self.networks {
            networks.refresh(true);
            let (mut down, mut up) = (0, 0);
            for n in networks.values() {
                down += n.received();
                up += n.transmitted();
            }
            let per_second = |n: u64| (n as f32 / seconds.max(0.1)) as u64;
            out.push(reading(
                "Network",
                "Download",
                per_second(down) as f32,
                format!("{}/s", bytes(per_second(down))),
            ));
            out.push(reading(
                "Network",
                "Upload",
                per_second(up) as f32,
                format!("{}/s", bytes(per_second(up))),
            ));
        }
        out
    }
}

/// Fictional machine for screenshots and UI testing, so no real hardware is shown.
pub fn demo() -> (Vec<Section>, Vec<Section>, Vec<Section>, Facts) {
    let make = |title: &str, rows: &[(&str, &str)]| {
        let mut s = Section::stable(title);
        for (k, v) in rows {
            s.row(*k, *v);
        }
        s
    };
    let overview = vec![
        make(
            "Computer",
            &[("Model", "Demo Laptop 14"), ("Serial number", "DEMO-0000")],
        ),
        make(
            "Operating system",
            &[("Name", "Demo OS 1.0"), ("Architecture", "arm64")],
        ),
        make(
            "Processor (CPU)",
            &[
                ("Name", "Demo Processor"),
                ("Physical cores", "8"),
                ("Logical cores", "8"),
            ],
        ),
        make("Graphics (GPU)", &[("Name", "Demo Graphics"), ("GPU cores", "10")]),
        make(
            "Neural Engine (NPU)",
            &[("Name", "Demo Neural Engine"), ("Cores", "16")],
        ),
        make("Memory (RAM)", &[("Installed", "16 GB")]),
        make("Storage volumes", &[("/", "212 GB free of 512 GB")]),
    ];
    let hardware = vec![
        make("Storage", &[("Model", "Demo SSD"), ("Capacity", "512 GB")]),
        make("Camera", &[("Name", "Demo Camera")]),
        make(
            "Wi-Fi connection",
            &[("Generation", "Wi-Fi 6"), ("Link speed", "866 Mbit/s")],
        ),
        make("Audio", &[("Name", "Demo Speakers")]),
    ];
    let health = vec![
        make("Security", &[("Disk encryption", "On"), ("Firewall", "On")]),
        make(
            "Charger",
            &[
                ("Plugged in", "Yes"),
                ("Charger power", "65 W"),
                ("Right now", "Keeping up"),
            ],
        ),
        make(
            "Battery health",
            &[
                ("Maximum capacity", "91%"),
                ("Charge cycles", "120"),
                ("Condition", "Good"),
            ],
        ),
    ];
    let facts = Facts {
        ram: 16 << 30,
        ram_used: 9 << 30,
        disk_total: 512 << 30,
        disk_free: 212 << 30,
        uptime_secs: 93_600,
        unified_memory: true,
        battery_capacity_pct: Some(91),
        ..Default::default()
    };
    (overview, hardware, health, facts)
}

pub fn demo_readings(tick: u32) -> Vec<Reading> {
    let wave = |base: f32, swing: f32, phase: f32| base + swing * ((tick as f32 / 4.0 + phase).sin());
    let mut out = Vec::new();
    for (name, base) in [("CPU die", 52.0), ("GPU die", 47.0), ("Battery", 31.0), ("SSD", 36.0)] {
        let t = wave(base, 4.0, base);
        out.push(reading("Temperatures", name, t, format!("{t:.1} °C")));
    }
    for (name, base) in [("Fan 1", 1800.0), ("Fan 2", 1950.0)] {
        let r = wave(base, 200.0, base);
        out.push(reading("Fans", name, r, format!("{r:.0} of 6000 RPM")));
    }
    let load = wave(24.0, 12.0, 1.0);
    out.push(reading("CPU load", "All cores", load, format!("{load:.0}%")));
    out
}
