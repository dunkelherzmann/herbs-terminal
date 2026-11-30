//! Small pieces of the system the window toolkit doesn't reach.

/// Hides every window of the app (⌘H).
#[cfg(target_os = "macos")]
pub fn hide_app() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).hide(None);
    }
}

/// Secure Keyboard Entry: while on, no other app can read the keys typed.
#[cfg(target_os = "macos")]
pub fn secure_keyboard_entry(on: bool) {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn EnableSecureEventInput() -> i32;
        fn DisableSecureEventInput() -> i32;
    }
    // SAFETY: both take no arguments and only change the system's secure input count for this process.
    unsafe {
        if on {
            EnableSecureEventInput();
        } else {
            DisableSecureEventInput();
        }
    }
}

/// Whether macOS reports secure input on (any app's), for the test bridge.
#[cfg(target_os = "macos")]
pub fn secure_input_on() -> bool {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn IsSecureEventInputEnabled() -> u8;
    }
    // SAFETY: takes no arguments and only reads the system's secure input state.
    unsafe { IsSecureEventInputEnabled() != 0 }
}

#[cfg(not(target_os = "macos"))]
pub fn secure_input_on() -> bool {
    false
}

/// Blur behind a see-through terminal: the window server blurs what's behind the app's terminal windows (titled
/// "Herb's Terminal"); radius 0 turns it off. Uses SkyLight's background blur, as there is no public call for it.
#[cfg(target_os = "macos")]
pub fn blur_behind_windows(radius: u32) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    type MainConnection = unsafe extern "C" fn() -> i32;
    type SetBlur = unsafe extern "C" fn(i32, u32, u32) -> i32;
    let Some(mtm) = MainThreadMarker::new() else { return };
    let (Some(connection), Some(set_blur)) =
        (test_desktop::symbol::<MainConnection>(c"SLSMainConnectionID"), test_desktop::symbol::<SetBlur>(c"SLSSetWindowBackgroundBlurRadius"))
    else {
        return;
    };
    for window in NSApplication::sharedApplication(mtm).windows().iter() {
        let number = window.windowNumber();
        if number > 0 && window.title().to_string() == "Herb's Terminal" {
            // SAFETY: SkyLight's functions with these signatures; the window number belongs to this app.
            unsafe {
                set_blur(connection(), number as u32, radius);
            }
        }
    }
}

/// Keep on Top also floats over other apps' full-screen windows.
#[cfg(target_os = "macos")]
pub fn float_over_full_screen(on: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSWindowCollectionBehavior};
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    for window in app.windows().iter() {
        let mut behavior = window.collectionBehavior();
        if on {
            behavior |= NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::CanJoinAllSpaces;
        } else {
            behavior &= !(NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::CanJoinAllSpaces);
        }
        window.setCollectionBehavior(behavior);
    }
}

/// The feature tests' own desktop: a test copy started with `--test-desktop` makes a new, empty desktop (Space) of its
/// own and moves each window it shows there, so tests never run on a desktop in use and nothing else is on theirs.
/// The desktop goes when the test copy quits. macOS has no public API for desktops; this uses SkyLight's, which may
/// move only the app's own windows. If any call is missing, nothing moves.
pub mod test_desktop {
    use std::collections::HashSet;
    use std::ffi::{CStr, c_void};
    use std::sync::OnceLock;

    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSArray, NSNumber};

    type MainConnection = unsafe extern "C" fn() -> i32;
    type CreateSpace = unsafe extern "C" fn(i32, i32, *const c_void) -> u64;
    type DestroySpace = unsafe extern "C" fn(i32, u64);
    type SpacesForWindows = unsafe extern "C" fn(i32, i32, *const c_void) -> *const c_void;
    type ChangeSpaces = unsafe extern "C" fn(i32, *const c_void, *const c_void);

    pub(crate) fn symbol<T>(name: &CStr) -> Option<T> {
        // SAFETY: dlopen/dlsym with constant, NUL-terminated names; the result is checked before use and the
        // caller names the C signature SkyLight exports for that symbol.
        unsafe {
            let lib = libc::dlopen(c"/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight".as_ptr(), libc::RTLD_LAZY);
            if lib.is_null() {
                return None;
            }
            let f = libc::dlsym(lib, name.as_ptr());
            if f.is_null() { None } else { Some(std::mem::transmute_copy(&f)) }
        }
    }

    static SPACE: OnceLock<Option<u64>> = OnceLock::new();

    /// The desktop the test runner added in Mission Control for this run (`HERBS_TEST_SPACE`), if any. The runner
    /// removes it when the run ends; the test copy only moves its windows there.
    fn given_space() -> Option<u64> {
        std::env::var("HERBS_TEST_SPACE").ok()?.trim().parse().ok().filter(|space| *space != 0)
    }

    /// This test copy's own desktop: the one the runner gave it, or otherwise a private one made the first time
    /// it's needed (not shown in Mission Control).
    fn test_space() -> Option<u64> {
        *SPACE.get_or_init(|| {
            if let Some(space) = given_space() {
                return Some(space);
            }
            let connection: MainConnection = symbol(c"SLSMainConnectionID")?;
            let create: CreateSpace = symbol(c"SLSSpaceCreate")?;
            // SAFETY: SkyLight's space creation: connection, flags (1, an ordinary desktop) and no options.
            let space = unsafe { create(connection(), 1, std::ptr::null()) };
            (space != 0).then_some(space)
        })
    }

    /// Removes the test copy's private desktop (at quit); a desktop the runner gave it stays for the runner to
    /// remove. Its windows are put away first, so none of them shows up on the desktop in use as it goes.
    pub fn remove() {
        let Some(Some(space)) = SPACE.get() else { return };
        if given_space().is_some() {
            return;
        }
        let (Some(connection), Some(destroy)) = (symbol::<MainConnection>(c"SLSMainConnectionID"), symbol::<DestroySpace>(c"SLSSpaceDestroy")) else {
            return;
        };
        if let Some(mtm) = MainThreadMarker::new() {
            for window in NSApplication::sharedApplication(mtm).windows().iter() {
                window.orderOut(None);
            }
        }
        // SAFETY: the space was made by this connection in `test_space`.
        unsafe { destroy(connection(), *space) };
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(object: *const c_void);
    }

    fn numbers(windows: &[isize]) -> Retained<NSArray<NSNumber>> {
        let numbers: Vec<Retained<NSNumber>> = windows.iter().map(|n| NSNumber::new_isize(*n)).collect();
        NSArray::from_retained_slice(&numbers)
    }

    /// Moves the app's windows that haven't been placed yet onto the test copy's own desktop, off every other one.
    pub fn place(placed: &mut HashSet<isize>) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(mtm);
        let fresh: Vec<isize> = app.windows().iter().map(|w| w.windowNumber()).filter(|n| *n > 0 && !placed.contains(n)).collect();
        if fresh.is_empty() {
            return;
        }
        let (Some(space), Some(connection), Some(spaces_of), Some(add), Some(remove)) = (
            test_space(),
            symbol::<MainConnection>(c"SLSMainConnectionID"),
            symbol::<SpacesForWindows>(c"SLSCopySpacesForWindows"),
            symbol::<ChangeSpaces>(c"SLSAddWindowsToSpaces"),
            symbol::<ChangeSpaces>(c"SLSRemoveWindowsFromSpaces"),
        ) else {
            return;
        };
        let windows = numbers(&fresh);
        let windows_ptr = Retained::as_ptr(&windows).cast::<c_void>();
        let target = NSArray::from_retained_slice(&[NSNumber::new_u64(space)]);
        // SAFETY: SkyLight's calls take the connection and CFArrays of window and space numbers (NSArray is toll-free
        // bridged). The spaces the windows were on come back as an owned CFArray.
        unsafe {
            let cid = connection();
            let before = spaces_of(cid, 7, windows_ptr);
            add(cid, windows_ptr, Retained::as_ptr(&target).cast());
            if !before.is_null() {
                remove(cid, windows_ptr, before);
                CFRelease(before);
            }
        }
        placed.extend(fresh);
    }

}
