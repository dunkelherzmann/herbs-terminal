//! The version the program shows, worked out from the repository (`scripts/version.sh` says how): `HT_VERSION` when a
//! build script sets it, else the same count of commits. On Windows it also goes into the .exe with the app's icon and
//! name, so Explorer, the taskbar, Start and the file's Details tab show them.

use std::process::Command;

fn git(arguments: &[&str]) -> Option<String> {
    let out = Command::new("git").args(arguments).current_dir("..").output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

fn version() -> String {
    if let Some(version) = std::env::var("HT_VERSION").ok().filter(|v| !v.trim().is_empty()) {
        return version.trim().to_string();
    }
    let base = std::fs::read_to_string("../VERSION").expect("VERSION is in the repository");
    let patch = git(&["log", "-1", "--format=%H", "--", "VERSION"]).and_then(|since| git(&["rev-list", "--count", &format!("{since}..HEAD")]));
    format!("{}.{}", base.trim(), patch.unwrap_or_else(|| "0".into()))
}

fn main() {
    println!("cargo:rerun-if-changed=../VERSION");
    // Every commit and switch is written here.
    println!("cargo:rerun-if-changed=../.git/logs/HEAD");
    println!("cargo:rerun-if-changed=../windows/assets/HerbsTerminal.ico");
    println!("cargo:rerun-if-env-changed=HT_VERSION");
    let version = version();
    println!("cargo:rustc-env=HT_SHOWN_VERSION={version}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        #[cfg(windows)]
        {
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
