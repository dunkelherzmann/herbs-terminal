//! The audible bell on Linux: the desktop rings it through the xdg-system-bell Wayland protocol, so it plays the
//! alert sound (or flash) chosen in the desktop's own settings, as GNOME's apps do. One quiet connection of its own,
//! opened at the first bell and kept.

use parking_lot::Mutex;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1;

struct Quiet;

impl Dispatch<WlRegistry, GlobalListContents> for Quiet {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as wayland_client::Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<XdgSystemBellV1, ()> for Quiet {
    fn event(_: &mut Self, _: &XdgSystemBellV1, _: <XdgSystemBellV1 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// None until the first bell; then the connection and the desktop's bell, or nothing when the desktop has none
/// (X11, or a compositor without the protocol).
static BELL: Mutex<Option<Option<(Connection, XdgSystemBellV1)>>> = Mutex::new(None);

fn open() -> Option<(Connection, XdgSystemBellV1)> {
    let connection = Connection::connect_to_env().ok()?;
    let (globals, queue) = registry_queue_init::<Quiet>(&connection).ok()?;
    let bell = globals.bind::<XdgSystemBellV1, _, _>(&queue.handle(), 1..=1, ()).ok()?;
    Some((connection, bell))
}

/// Rings the desktop's bell; false when it has none.
pub fn ring() -> bool {
    let mut held = BELL.lock();
    let Some((connection, bell)) = held.get_or_insert_with(open) else { return false };
    bell.ring(None);
    if connection.flush().is_ok() {
        return true;
    }
    // The desktop went away (a restarted session): try again at the next bell.
    *held = None;
    false
}
