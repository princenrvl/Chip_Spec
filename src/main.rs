#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod check;
mod collect;
mod data;
#[cfg(target_os = "macos")]
mod mac;
mod ui;
mod update;
#[cfg(windows)]
mod win;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);

    if has("--version") {
        println!("Chip_Spec {}", env!("CARGO_PKG_VERSION"));
    } else if has("--json") {
        print_json();
    } else if let Err(e) = ui::run(has("--demo"), has("--sensors")) {
        fail(&format!(
            "Chip_Spec could not open its window. It needs OpenGL 2.0 or newer.\n\n{e}"
        ));
    }
}

fn fail(message: &str) {
    eprintln!("{message}");
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn MessageBoxW(window: *mut core::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
        }
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        // SAFETY: both strings are NUL-terminated and outlive the call.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                wide(message).as_ptr(),
                wide("Chip_Spec").as_ptr(),
                0x10,
            )
        };
    }
    std::process::exit(1);
}

/// Everything the app can read, for scripts and for testing the collectors.
fn print_json() {
    let (overview, mut facts) = collect::overview();
    let hardware = collect::hardware();
    let health = collect::health(&mut facts);
    let mut sensors = collect::Sensors::new();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let readings = sensors.read(0.5);

    let sections = |list: &[data::Section]| {
        list.iter()
            .map(|s| {
                let rows: Vec<_> = s.rows.iter().map(|(k, v)| serde_json::json!([k, v])).collect();
                serde_json::json!({ "title": s.title, "rows": rows })
            })
            .collect::<Vec<_>>()
    };
    let json = serde_json::json!({
        "overview": sections(&overview),
        "hardware": sections(&hardware),
        "health": sections(&health),
        "sensors": readings.iter().map(|r| serde_json::json!([r.group, r.name, r.shown])).collect::<Vec<_>>(),
    });
    println!("{}", serde_json::to_string_pretty(&json).unwrap_or_default());
}
