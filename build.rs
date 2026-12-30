//! Puts the icon and version details into the Windows executable.

fn main() {
    // The audio library imports calls that arrived in macOS 14.2; weak linking lets older Macs launch.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,CoreAudio");
    }
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("CompanyName", "NRVL");
        res.set("ProductName", "Chip_Spec");
        res.compile().expect("embed Windows resources");
    }
}
