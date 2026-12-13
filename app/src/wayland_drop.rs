//! Files dropped on the window under Wayland, where the window toolkit (winit 0.30) takes no drops.
//!
//! A data device of our own, on the toolkit's own Wayland connection, sees every drag that enters one of the app's
//! surfaces. A drag offering `text/uri-list` is accepted as a copy; on the drop the list is read, its `file://`
//! entries turned into paths, and sent to the window with where it landed. The first window's surface is known; a drop
//! on any other window says so, and goes to the newest of the others.

use std::io::Read;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};

const URI_LIST: &str = "text/uri-list";

/// One drop: on the first window (with the point, in logical pixels) or on another one.
#[derive(Debug, Clone)]
pub struct Dropped {
    pub on_first: bool,
    pub at: Option<(f64, f64)>,
    pub paths: Vec<std::path::PathBuf>,
}

#[derive(Default)]
struct Offer {
    types: Mutex<Vec<String>>,
}

struct State {
    first: Option<wayland_backend::client::ObjectId>,
    /// The drag over us now: its offer, the surface and the point.
    current: Option<(WlDataOffer, Option<WlSurface>, (f64, f64))>,
    send: Sender<Dropped>,
    wake: Arc<dyn Fn() + Send + Sync>,
    connection: Connection,
}

/// Starts listening on the toolkit's connection. `display` and `first_surface` are the raw `wl_display` and the first
/// window's `wl_surface`; they stay valid while the app runs.
///
/// # Safety
/// Both pointers must be the live objects of the window toolkit's connection.
pub unsafe fn start(
    display: *mut std::ffi::c_void,
    first_surface: *mut std::ffi::c_void,
    send: Sender<Dropped>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<(), String> {
    let backend = unsafe { wayland_backend::client::Backend::from_foreign_display(display.cast()) };
    let connection = Connection::from_backend(backend);
    let first = unsafe { wayland_backend::client::ObjectId::from_ptr(WlSurface::interface(), first_surface.cast()) }.ok();
    let (globals, mut queue) = registry_queue_init::<State>(&connection).map_err(|e| e.to_string())?;
    let handle = queue.handle();
    let manager: WlDataDeviceManager = globals.bind(&handle, 3..=3, ()).map_err(|e| format!("no data device manager: {e}"))?;
    let seat: WlSeat = globals.bind(&handle, 1..=1, ()).map_err(|e| format!("no seat: {e}"))?;
    let _device = manager.get_data_device(&seat, &handle, ());
    let mut state = State { first, current: None, send, wake, connection: connection.clone() };
    std::thread::Builder::new()
        .name("wayland-drops".into())
        .spawn(move || {
            let _keep = (manager, seat, _device);
            while queue.blocking_dispatch(&mut state).is_ok() {}
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// The paths in a `text/uri-list`: its `file://` entries, percent-decoded; comments and other schemes are skipped.
pub fn paths_from_uri_list(list: &str) -> Vec<std::path::PathBuf> {
    list.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("file://"))
        // `file:///path`, or `file://host/path` (the host is this computer's name).
        .filter_map(|rest| rest.find('/').map(|slash| &rest[slash..]))
        .filter_map(percent_decode)
        .map(std::path::PathBuf::from)
        .collect()
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

impl State {
    fn dropped(&mut self) {
        let Some((offer, surface, at)) = self.current.take() else { return };
        let (mut read, write) = match std::io::pipe() {
            Ok(p) => p,
            Err(_) => return offer.destroy(),
        };
        offer.receive(URI_LIST.into(), std::os::fd::AsFd::as_fd(&write));
        drop(write);
        let _ = self.connection.flush();
        let mut list = String::new();
        let _ = read.read_to_string(&mut list);
        offer.finish();
        offer.destroy();
        let paths = paths_from_uri_list(&list);
        if paths.is_empty() {
            return;
        }
        let on_first = surface.is_some_and(|s| Some(s.id()) == self.first);
        let _ = self.send.send(Dropped { on_first, at: on_first.then_some(at), paths });
        (self.wake)();
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(state: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_device::Event::Enter { serial, surface, x, y, id } => {
                let Some(offer) = id else { return };
                let wanted = offer.data::<Offer>().is_some_and(|o| o.types.lock().unwrap().iter().any(|t| t == URI_LIST));
                if wanted {
                    offer.accept(serial, Some(URI_LIST.into()));
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                    state.current = Some((offer, Some(surface), (x, y)));
                } else {
                    offer.accept(serial, None);
                    offer.destroy();
                }
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if let Some((_, _, at)) = state.current.as_mut() {
                    *at = (x, y);
                }
            }
            wl_data_device::Event::Leave => {
                if let Some((offer, _, _)) = state.current.take() {
                    offer.destroy();
                }
            }
            wl_data_device::Event::Drop => state.dropped(),
            // The clipboard's offers belong to the clipboard's own data device; ours lets them go.
            wl_data_device::Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Offer::default()),
    ]);
}

impl Dispatch<WlDataOffer, Offer> for State {
    fn event(_: &mut Self, _: &WlDataOffer, event: wl_data_offer::Event, data: &Offer, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            data.types.lock().unwrap().push(mime_type);
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlDataDeviceManager, ()> for State {
    fn event(_: &mut Self, _: &WlDataDeviceManager, _: <WlDataDeviceManager as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlSeat, ()> for State {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_lists_become_paths() {
        let list = "# from Files\r\nfile:///home/herb/My%20Files/it's.txt\r\nfile://host/tmp/a%25b\r\nhttps://example.com/x\r\n\r\nfile:///tmp/plain\r\n";
        let paths: Vec<String> = paths_from_uri_list(list).iter().map(|p| p.display().to_string()).collect();
        assert_eq!(paths, ["/home/herb/My Files/it's.txt", "/tmp/a%b", "/tmp/plain"]);
    }

    #[test]
    fn bad_escapes_are_skipped() {
        assert!(paths_from_uri_list("file:///tmp/%zz\n").is_empty());
        assert_eq!(paths_from_uri_list("file:///tmp/100%\n").len(), 0);
    }
}
