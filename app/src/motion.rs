//! The system's Reduce Motion setting: macOS's Reduce Motion, GNOME's Animations switch (read through the desktop's
//! settings portal), Windows' "Animation effects". A thread reads it every two seconds, so a change made while the
//! app runs applies within moments and the window never waits on the system. With it on, the app's own animations
//! stop and the visual bell's flash is softer and slower.
//!
//! On Linux the same thread reads GNOME's cursor-blink setting: a blinking cursor blinks only while the desktop's
//! cursors blink, as in Ptyxis.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;

static SYSTEM: AtomicBool = AtomicBool::new(false);
/// The desktop lets cursors blink (GNOME's cursor-blink; always on elsewhere).
static DESKTOP_BLINK: AtomicBool = AtomicBool::new(true);
/// The test bridge's choice: 0 follows the system, 1 off, 2 on.
static OVERRIDE: AtomicU8 = AtomicU8::new(0);

/// Starts reading the setting (once); `wake` is called when it changes.
pub fn watch(wake: Arc<dyn Fn() + Send + Sync>) {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        SYSTEM.store(read_system(), Ordering::Relaxed);
        DESKTOP_BLINK.store(read_blink(), Ordering::Relaxed);
        let _ = std::thread::Builder::new().name("reduce-motion".into()).spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let now = read_system();
                let blink = read_blink();
                if (SYSTEM.swap(now, Ordering::Relaxed) != now) | (DESKTOP_BLINK.swap(blink, Ordering::Relaxed) != blink) {
                    wake();
                }
            }
        });
    });
}

/// True when motion should be reduced.
pub fn reduce() -> bool {
    match OVERRIDE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => SYSTEM.load(Ordering::Relaxed),
    }
}

/// Whether a cursor set to blink should blink: the profile's choice, as long as the desktop's cursors blink.
pub fn cursor_blinks(profile: bool) -> bool {
    profile && DESKTOP_BLINK.load(Ordering::Relaxed)
}

/// For the test bridge: Some(on) sets the setting for this copy only, None follows the system again.
pub fn set_override(on: Option<bool>) {
    OVERRIDE.store(match on {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    }, Ordering::Relaxed);
}

#[cfg(target_os = "macos")]
fn read_system() -> bool {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    // SAFETY: NSWorkspace's shared instance always exists, may be used from any thread, and the property is a
    // plain BOOL getter.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return false;
        }
        msg_send![workspace, accessibilityDisplayShouldReduceMotion]
    }
}

/// One of GNOME's interface settings, through the desktop's settings portal; None when it can't be read.
#[cfg(target_os = "linux")]
fn read_gnome(key: &str) -> Option<bool> {
    use std::sync::OnceLock;
    static CONNECTION: OnceLock<Option<zbus::blocking::Connection>> = OnceLock::new();
    let connection = CONNECTION.get_or_init(|| zbus::blocking::Connection::session().ok()).as_ref()?;
    let reply = connection
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &("org.gnome.desktop.interface", key),
        )
        .ok()?;
    let value = reply.body().deserialize::<zbus::zvariant::OwnedValue>().ok()?;
    bool::try_from(value).ok()
}

#[cfg(target_os = "linux")]
fn read_system() -> bool {
    read_gnome("enable-animations").is_some_and(|animations| !animations)
}

/// A desktop that doesn't say lets the cursor blink.
#[cfg(target_os = "linux")]
fn read_blink() -> bool {
    read_gnome("cursor-blink").unwrap_or(true)
}

#[cfg(not(target_os = "linux"))]
fn read_blink() -> bool {
    true
}

#[cfg(windows)]
fn read_system() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let mut animations: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL into the pointer it is given.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut animations as *mut i32).cast(), 0) };
    ok != 0 && animations == 0
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn read_system() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_override_wins_and_can_be_dropped() {
        set_override(Some(true));
        assert!(reduce());
        set_override(Some(false));
        assert!(!reduce());
        set_override(None);
        assert_eq!(reduce(), SYSTEM.load(Ordering::Relaxed));
    }

    #[test]
    fn the_cursor_blinks_only_when_the_profile_and_the_desktop_say_so() {
        DESKTOP_BLINK.store(true, Ordering::Relaxed);
        assert!(cursor_blinks(true));
        assert!(!cursor_blinks(false));
        DESKTOP_BLINK.store(false, Ordering::Relaxed);
        assert!(!cursor_blinks(true));
        DESKTOP_BLINK.store(true, Ordering::Relaxed);
    }
}
