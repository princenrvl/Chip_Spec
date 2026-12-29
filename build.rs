//! Puts the icon and version details into the Windows executable.

fn main() {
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
