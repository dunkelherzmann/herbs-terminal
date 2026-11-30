//! On Windows, puts the app's icon, name and version into the .exe, so Explorer, the taskbar, Start and the file's
//! Details tab show them. The version comes from `HT_VERSION` (set by windows/scripts/build.ps1), else the crate's.

fn main() {
    println!("cargo:rerun-if-changed=../windows/assets/HerbsTerminal.ico");
    println!("cargo:rerun-if-env-changed=HT_VERSION");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        #[cfg(windows)]
        {
            let version = std::env::var("HT_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string());
            let mut resource = winresource::WindowsResource::new();
            resource.set_icon("../windows/assets/HerbsTerminal.ico");
            resource.set("ProductName", "Herb's Terminal");
            resource.set("FileDescription", "Herb's Terminal");
            resource.set("ProductVersion", &version);
            resource.set("FileVersion", &version);
            resource.set("LegalCopyright", "Copyright (c) 2026 Herbert Cisneros");
            // winresource writes an apostrophe as \', which the resource compiler keeps as it is: "Herb\'s Terminal".
            let file = std::path::Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("herbs-terminal.rc");
            resource.write_resource_file(&file).expect("the resource file can be written");
            let text = std::fs::read_to_string(&file).expect("the resource file can be read");
            std::fs::write(&file, text.replace("\\'", "'")).expect("the resource file can be written");
            resource.set_resource_file(&file.to_string_lossy());
            resource.compile().expect("the Windows resource compiler adds the icon and version");
        }
    }
}
