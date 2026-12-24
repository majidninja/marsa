//! Gives `marsa.exe` its icon and the details Windows shows for a program
//! (Properties > Details, Task Manager, security prompts). Does nothing for
//! other targets.

fn main() {
    const ICON: &str = "../../packaging/windows/marsa.ico";
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    // The target's system; `cfg(windows)` here would be the building machine's.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // The file and product versions come from Cargo's package version.
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(ICON)
        .set("ProductName", "Marsa")
        // Task Manager shows this as the program's name.
        .set("FileDescription", "Marsa")
        .set("CompanyName", "Marsa")
        .set("Comments", env!("CARGO_PKG_DESCRIPTION"))
        .set("LegalCopyright", "Copyright (C) 2026 Majid Ali. GPL-3.0-or-later")
        .set("InternalName", "marsa")
        .set("OriginalFilename", "marsa.exe");
    resource.compile().expect("the Windows resources (icon, version) must compile");
}
