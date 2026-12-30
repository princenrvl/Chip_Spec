//! The one data shape every tab, the report and `--json` share, plus the pure logic on it.

use std::collections::BTreeSet;

#[derive(Clone, Default, Debug)]
pub struct Section {
    pub title: String,
    pub rows: Vec<(String, String)>,
    /// Part of the machine itself, so it is compared against the saved snapshot.
    pub stable: bool,
}

impl Section {
    pub fn new(title: impl Into<String>) -> Self {
        Section {
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn stable(title: impl Into<String>) -> Self {
        Section {
            stable: true,
            ..Self::new(title)
        }
    }

    /// Adds a row unless the value is empty: an unknown value is left out, never invented.
    pub fn row(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let value = value.into();
        let value = value.trim();
        if !value.is_empty() {
            self.rows.push((key.into(), value.to_string()));
        }
    }
}

/// Numbers the health verdicts and AI estimate are built from.
#[derive(Clone, Default)]
pub struct Facts {
    pub ram: u64,
    pub ram_used: u64,
    pub swap_used: u64,
    pub disk_total: u64,
    pub disk_free: u64,
    pub uptime_secs: u64,
    /// Dedicated video memory, when the GPU has its own.
    pub vram: Option<u64>,
    pub unified_memory: bool,
    pub battery_capacity_pct: Option<u32>,
    pub failing_drives: Vec<String>,
    /// Protections that were read and are switched off.
    pub security_off: Vec<String>,
    /// Plugged in, yet the battery is still emptying.
    pub draining_on_power: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Level {
    Good,
    Warn,
    Bad,
}

pub const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Sizes in the units people see in their OS: 1024-based.
pub fn bytes(n: u64) -> String {
    let mut v = n as f64;
    let mut unit = 0;
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 || (v - v.round()).abs() < 0.05 {
        format!("{v:.0} {}", UNITS[unit])
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

pub fn duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else {
        format!("{h} h {m} min")
    }
}

pub fn verdicts(f: &Facts) -> Vec<(Level, String)> {
    let mut out = Vec::new();
    if f.disk_total > 0 {
        let pct = f.disk_free as f64 / f.disk_total as f64 * 100.0;
        let level = if pct < 5.0 {
            Level::Bad
        } else if pct < 12.0 {
            Level::Warn
        } else {
            Level::Good
        };
        out.push((
            level,
            format!("System drive has {} free ({pct:.0}%).", bytes(f.disk_free)),
        ));
    }
    if f.ram > 0 {
        let pct = f.ram_used as f64 / f.ram as f64 * 100.0;
        if pct > 90.0 || f.swap_used > f.ram / 2 {
            out.push((
                Level::Warn,
                format!(
                    "Memory is under pressure: {pct:.0}% used, {} swapped. Close some apps.",
                    bytes(f.swap_used)
                ),
            ));
        } else {
            out.push((
                Level::Good,
                format!("Memory is fine: {pct:.0}% of {} in use.", bytes(f.ram)),
            ));
        }
    }
    if let Some(cap) = f.battery_capacity_pct {
        let (level, note) = match cap {
            80.. => (Level::Good, "healthy"),
            60..=79 => (Level::Warn, "worn, consider a replacement soon"),
            _ => (Level::Bad, "badly worn, replace it"),
        };
        out.push((level, format!("Battery holds {cap}% of its original charge: {note}.")));
    }
    for d in &f.failing_drives {
        out.push((
            Level::Bad,
            format!("Drive {d} reports a health problem. Back up your files now."),
        ));
    }
    for name in &f.security_off {
        out.push((Level::Warn, format!("{name} is switched off.")));
    }
    if f.draining_on_power {
        out.push((
            Level::Warn,
            "The battery is draining while plugged in: the charger may be too weak, or a battery charge limit is on."
                .into(),
        ));
    }
    if f.uptime_secs > 14 * 86400 {
        out.push((
            Level::Warn,
            format!("Running for {} without a restart.", duration(f.uptime_secs)),
        ));
    }
    out
}

/// A charger is too weak when power is connected but current still leaves the battery.
/// Holding at 80% or trickling a few mA is normal.
#[cfg(any(target_os = "macos", test))]
pub fn draining(plugged_in: bool, milliamps: i64) -> bool {
    plugged_in && milliamps < -100
}

pub fn wifi_generation(phy: &str) -> &'static str {
    match phy.rsplit('.').next().unwrap_or_default() {
        "11be" => "Wi-Fi 7",
        "11ax" => "Wi-Fi 6",
        "11ac" => "Wi-Fi 5",
        "11n" => "Wi-Fi 4",
        "11a" | "11b" | "11g" => "Older than Wi-Fi 4",
        _ => "",
    }
}

/// Memory slots as the firmware describes them; soldered machines often report this loosely.
#[cfg(any(windows, test))]
pub fn memory_upgrade(slots: u64, fitted: u64, installed: u64, maximum: u64) -> Section {
    let mut s = Section::new("Upgrade advice (as reported by firmware)");
    if slots > 0 {
        let free = slots.saturating_sub(fitted);
        s.row("Memory slots", format!("{slots} total, {free} free"));
    }
    if maximum > 0 {
        s.row("Most memory supported", bytes(maximum));
        if maximum > installed && installed > 0 {
            s.row("Room to add", bytes(maximum - installed));
        }
    }
    s.row(
        "Check first",
        "Some laptops solder memory on. Confirm in the maker's manual before buying.",
    );
    s
}

/// Rough guide to which local AI language models fit, at 4-bit quantisation.
pub fn ai_readiness(f: &Facts) -> Section {
    let mut s = Section::new("Local AI readiness (rough estimate)");
    let ram = f.ram as f64 / GIB;
    let (usable, from) = match f.vram {
        Some(v) if !f.unified_memory => (v as f64 / GIB, "video memory"),
        // Unified memory is shared with the OS; about 70% is practical for a model.
        _ if f.unified_memory => (ram * 0.7, "unified memory"),
        _ => (ram * 0.6, "system memory, on the CPU"),
    };
    // About 0.65 GB per billion parameters, plus 1.5 GB for context and runtime.
    let billions = ((usable - 1.5) / 0.65).max(0.0);
    s.row("Memory available to a model", format!("about {usable:.0} GB of {from}"));
    s.row(
        "Largest model that should fit",
        if billions < 1.0 {
            "very small models only".to_string()
        } else {
            format!("about {billions:.0} billion parameters")
        },
    );
    s.row(
        "Verdict",
        match billions as u32 {
            0..=3 => "Small helper models",
            4..=9 => "Good for 7B class chat models",
            10..=29 => "Good for 13B to 20B class models",
            _ => "Can run large 30B+ models",
        },
    );
    s
}

const PRIVATE_KEYS: [&str; 11] = [
    "serial",
    "uuid",
    "udid",
    "address",
    "unique id",
    "uid",
    "host name",
    "computer name",
    "user",
    "ssid",
    "router",
];

pub fn is_private(key: &str) -> bool {
    let k = key.to_lowercase().replace(['_', '-'], " ");
    PRIVATE_KEYS.iter().any(|p| k.contains(p))
}

fn owned(text: &str) -> bool {
    text.contains("'s ") || text.contains("’s ")
}

/// The section with identifiers and personal names hidden, for the screen and the report.
pub fn masked(s: &Section) -> Section {
    // Bluetooth devices, and phones used as a camera or microphone, carry their owner's name.
    let personal = s.title.starts_with("Bluetooth device") || owned(&s.title);
    let title = if personal {
        s.title.split(':').next().unwrap_or_default().to_string()
    } else {
        s.title.clone()
    };
    let rows = s
        .rows
        .iter()
        .map(|(k, v)| {
            let value = if is_private(k) || owned(v) {
                "(hidden)".to_string()
            } else {
                v.clone()
            };
            // Volume names are row keys ("/Volumes/Sam's Backup").
            let key = if owned(k) {
                "(hidden name)".to_string()
            } else {
                k.clone()
            };
            (key, value)
        })
        .collect();
    Section {
        title,
        rows,
        stable: s.stable,
    }
}

/// Plain-text report. With `mask`, identifiers and personal names are hidden.
pub fn report(sections: &[Section], mask: bool) -> String {
    let mut out = String::from("Chip_Spec report\n");
    for s in sections {
        let hidden;
        let s = if mask {
            hidden = masked(s);
            &hidden
        } else {
            s
        };
        out.push_str(&format!("\n== {} ==\n", s.title));
        for (k, v) in &s.rows {
            out.push_str(&format!("{k}: {v}\n"));
        }
    }
    out
}

/// One line per fact about the machine, for saving and comparing.
pub fn inventory(sections: &[Section]) -> String {
    sections
        .iter()
        .filter(|s| s.stable)
        .flat_map(|s| {
            s.rows
                .iter()
                // Versions change with every system update.
                .filter(|(k, _)| !is_private(k) && !k.to_lowercase().contains("version"))
                .map(move |(k, v)| format!("{} / {k}: {v}\n", s.title))
        })
        .collect()
}

/// Lines that disappeared ("Was") and appeared ("Now") since the snapshot.
pub fn changes(old: &str, new: &str) -> Vec<String> {
    let old: BTreeSet<&str> = old.lines().collect();
    let new: BTreeSet<&str> = new.lines().collect();
    old.difference(&new)
        .map(|l| format!("Was  {l}"))
        .chain(new.difference(&old).map(|l| format!("Now  {l}")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(16 << 30), "16 GB");
        assert_eq!(bytes(1536), "1.5 KB");
    }

    #[test]
    fn report_masks_identifiers() {
        let mut s = Section::new("Computer");
        s.row("Serial number", "ABC123");
        s.row("MAC Address", "aa:bb");
        s.row("Model", "Box");
        s.row("Empty", "  ");
        let r = report(&[s.clone()], true);
        assert!(!r.contains("ABC123") && !r.contains("aa:bb") && !r.contains("Empty"));
        assert!(r.contains("Model: Box"));
        assert!(report(&[s], false).contains("ABC123"));
        let mut phone = Section::new("Camera: Sam's iPhone");
        phone.row("Name", "Sam’s iPhone");
        assert!(!report(&[phone], true).contains("Sam"));
        let mut volume = Section::new("Storage volumes");
        volume.row("/Volumes/Sam's Backup", "1 GB free");
        assert!(!report(&[volume], true).contains("Sam"));
    }

    #[test]
    fn detects_changed_hardware() {
        let mut a = Section::stable("Memory");
        a.row("Installed", "16 GB");
        let mut b = Section::stable("Memory");
        b.row("Installed", "8 GB");
        let c = changes(&inventory(&[a.clone()]), &inventory(&[b]));
        assert_eq!(c.len(), 2);
        assert!(changes(&inventory(&[a.clone()]), &inventory(&[a])).is_empty());
    }

    #[test]
    fn charger_rule() {
        assert!(draining(true, -900));
        assert!(!draining(true, 0), "held at 80% is normal");
        assert!(!draining(false, -900), "on battery it should drain");
    }

    #[test]
    fn free_memory_slots() {
        let s = memory_upgrade(4, 1, 8 << 30, 64 << 30);
        assert_eq!(s.rows[0].1, "4 total, 3 free");
        assert_eq!(s.rows[2].1, "56 GB");
        assert_eq!(wifi_generation("802.11ax"), "Wi-Fi 6");
    }

    #[test]
    fn verdicts_flag_problems() {
        let f = Facts {
            disk_total: 100,
            disk_free: 2,
            battery_capacity_pct: Some(50),
            ..Default::default()
        };
        let v = verdicts(&f);
        assert_eq!(v.iter().filter(|(l, _)| *l == Level::Bad).count(), 2);
    }

    #[test]
    fn ai_estimate_scales_with_memory() {
        let small = ai_readiness(&Facts {
            ram: 8 << 30,
            unified_memory: true,
            ..Default::default()
        });
        let big = ai_readiness(&Facts {
            ram: 64 << 30,
            unified_memory: true,
            ..Default::default()
        });
        assert_ne!(small.rows[2].1, big.rows[2].1);
    }
}
