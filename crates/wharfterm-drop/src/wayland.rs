//! The Wayland side: a data device beside the clipboard's.

use std::ffi::OsString;
use std::io::{PipeReader, PipeWriter, Read};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Duration;

use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
};

use crate::Drag;

/// The form file managers offer files in.
const URI_LIST: &str = "text/uri-list";

/// Wait this long before asking for a data device. GNOME offers a drag only
/// to a client's newest one, so it must come after the clipboard's, which
/// is made on another thread while the window opens.
const SETTLE: Duration = Duration::from_secs(1);

/// The longest list of files taken, in bytes.
const MAX_LIST: usize = 16 * 1024 * 1024;

/// Listens while it lives. Must be dropped before the window's connection
/// closes: dropping it ends the thread that uses the connection.
pub struct Listener {
    /// Closed to end the thread.
    stop: Option<PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Tell `on` about files dragged over the window whose display `window`
/// gives. `None` when it is not a Wayland window (winit reports drops
/// itself there) or no thread could be started. The [`Listener`] must not
/// outlive the window.
pub fn listen(
    window: &impl HasDisplayHandle,
    on: impl Fn(Drag) + Send + 'static,
) -> Option<Listener> {
    let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: the pointer comes from a live window, so it is a valid
    // `wl_display`, and it stays valid while the backend is used: only the
    // thread below keeps the backend, and `Listener` joins it when dropped,
    // which the caller does before the window goes.
    #[allow(unsafe_code)]
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let (stopped, stop) = std::io::pipe().ok()?;
    let thread = std::thread::Builder::new().name("file-drop".into()).spawn(move || {
        let connection = Connection::from_backend(backend);
        // Without a connection there is nothing to report to anybody.
        let _ = run(&connection, &stopped, Box::new(on));
    });
    Some(Listener { stop: Some(stop), thread: Some(thread.ok()?) })
}

type Failed = Box<dyn std::error::Error>;

fn run(connection: &Connection, stopped: &PipeReader, on: Box<dyn Fn(Drag)>) -> Result<(), Failed> {
    let settle = Timespec::try_from(SETTLE)?;
    let ended = PollFlags::IN | PollFlags::HUP;
    if poll(&mut [PollFd::new(stopped, ended)], Some(&settle))? > 0 {
        return Ok(());
    }
    let (globals, mut queue) = registry_queue_init::<State>(connection)?;
    let handle = queue.handle();
    let manager: WlDataDeviceManager = globals.bind(&handle, 1..=3, ())?;
    let seat: WlSeat = globals.bind(&handle, 1..=1, ())?;
    let device = manager.get_data_device(&seat, &handle, ());
    let mut state = State { on, offers: Vec::new(), over: None, reading: None };

    loop {
        queue.dispatch_pending(&mut state)?;
        queue.flush()?;
        let Some(guard) = queue.prepare_read() else { continue };
        let (display, stop, list) = {
            let fd = guard.connection_fd();
            let mut fds = vec![PollFd::new(&fd, PollFlags::IN), PollFd::new(stopped, ended)];
            if let Some(reading) = &state.reading {
                fds.push(PollFd::new(&reading.from, ended));
            }
            match poll(&mut fds, None) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            }
            let ready = |at: usize| fds.get(at).is_some_and(|fd| !fd.revents().is_empty());
            (ready(0), ready(1), ready(2))
        };
        if stop {
            break;
        }
        if display {
            match guard.read() {
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == std::io::ErrorKind::WouldBlock => {}
                result => _ = result?,
            }
        } else {
            drop(guard);
        }
        if list {
            state.read_list();
        }
    }
    if device.version() >= 2 {
        device.release();
    }
    let _ = connection.flush();
    Ok(())
}

/// Something offered by a drag or by the clipboard (which one is told
/// later).
struct Offer {
    offer: WlDataOffer,
    files: bool,
    /// The compositor agreed on copying.
    agreed: bool,
}

/// The list of dropped files on its way from the other program.
struct Reading {
    from: PipeReader,
    list: Vec<u8>,
    offer: WlDataOffer,
}

struct State {
    on: Box<dyn Fn(Drag)>,
    offers: Vec<Offer>,
    /// The offer of the files over the window.
    over: Option<ObjectId>,
    reading: Option<Reading>,
}

impl State {
    fn offer(&mut self, id: &ObjectId) -> Option<&mut Offer> {
        self.offers.iter_mut().find(|offer| offer.offer.id() == *id)
    }

    fn take(&mut self, id: &ObjectId) -> Option<Offer> {
        let at = self.offers.iter().position(|offer| offer.offer.id() == *id)?;
        Some(self.offers.swap_remove(at))
    }

    /// The files were let go: ask for their names.
    fn dropped(&mut self, connection: &Connection) {
        let Some(offer) = self.over.take().and_then(|id| self.take(&id)) else { return };
        // Finishing a drag nobody agreed on is an error that would end the
        // window's connection.
        let pipe = if offer.agreed { std::io::pipe().ok() } else { None };
        let Some((from, to)) = pipe else {
            offer.offer.destroy();
            (self.on)(Drag::Left);
            return;
        };
        offer.offer.receive(URI_LIST.to_owned(), to.as_fd());
        // Sent before our end closes with `to`.
        let _ = connection.flush();
        if let Some(old) = self.reading.take() {
            old.offer.destroy();
        }
        self.reading = Some(Reading { from, list: Vec::new(), offer: offer.offer });
    }

    /// Some of the list arrived, or its end.
    fn read_list(&mut self) {
        let Some(reading) = &mut self.reading else { return };
        let mut some = [0; 4096];
        match reading.from.read(&mut some) {
            Ok(count) if count > 0 && reading.list.len() < MAX_LIST => {
                reading.list.extend_from_slice(&some[..count]);
                return;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => return,
            _ => {}
        }
        let Some(reading) = self.reading.take() else { return };
        if reading.offer.version() >= 3 {
            reading.offer.finish();
        }
        reading.offer.destroy();
        (self.on)(Drag::Dropped(paths(&reading.list)));
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        state: &mut State,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        connection: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                // Before version 3 there is nothing to agree on.
                let agreed = id.version() < 3;
                state.offers.push(Offer { offer: id, files: false, agreed });
            }
            wl_data_device::Event::Enter { serial, id: Some(id), .. } => {
                let Some(offer) = state.offer(&id.id()) else { return };
                if !offer.files {
                    offer.offer.accept(serial, None);
                    return;
                }
                offer.offer.accept(serial, Some(URI_LIST.to_owned()));
                if offer.offer.version() >= 3 {
                    offer.offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                state.over = Some(id.id());
                (state.on)(Drag::Over);
            }
            wl_data_device::Event::Leave => {
                // Also comes after a drop, when `over` is taken already.
                if let Some(offer) = state.over.take().and_then(|id| state.take(&id)) {
                    offer.offer.destroy();
                    (state.on)(Drag::Left);
                }
            }
            wl_data_device::Event::Drop => state.dropped(connection),
            // The clipboard's: another part of the window reads that.
            wl_data_device::Event::Selection { id: Some(id) } => {
                if let Some(offer) = state.take(&id.id()) {
                    offer.offer.destroy();
                }
            }
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(
        state: &mut State,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(known) = state.offer(&offer.id()) else { return };
        match event {
            wl_data_offer::Event::Offer { mime_type } if mime_type == URI_LIST => {
                known.files = true;
            }
            wl_data_offer::Event::Action { dnd_action } => {
                known.agreed = dnd_action == WEnum::Value(DndAction::Copy);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut State,
        _: &WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

delegate_noop!(State: WlDataDeviceManager);

/// The local files in a `text/uri-list`: one `file://` address a line,
/// `#` lines are comments. Files elsewhere (`sftp://`, ...) are left out.
fn paths(list: &[u8]) -> Vec<PathBuf> {
    let lines = list.split(|&byte| byte == b'\n').map(|line| line.trim_ascii());
    lines.filter_map(path).collect()
}

fn path(address: &[u8]) -> Option<PathBuf> {
    let rest = address.strip_prefix(b"file:")?;
    // `file:///path`, `file://host/path` or `file:/path`.
    let path = match rest.strip_prefix(b"//") {
        Some(rest) => &rest[rest.iter().position(|&byte| byte == b'/')?..],
        None => rest,
    };
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.iter().copied();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            decoded.push(byte);
            continue;
        }
        let digits = [bytes.next()?, bytes.next()?];
        let digits = std::str::from_utf8(&digits).ok()?;
        decoded.push(u8::from_str_radix(digits, 16).ok()?);
    }
    decoded.starts_with(b"/").then(|| PathBuf::from(OsString::from_vec(decoded)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_addresses_become_paths() {
        let list = b"# two files\r\nfile:///home/ada/My%20notes.txt\r\n\
            file://laptop/srv/caf%C3%A9\r\nsftp://web1/etc/hosts\r\nfile:/tmp/x\r\n";
        let expected = ["/home/ada/My notes.txt", "/srv/café", "/tmp/x"].map(PathBuf::from);
        assert_eq!(paths(list), expected);
    }

    #[test]
    fn broken_addresses_are_left_out() {
        assert!(paths(b"").is_empty());
        assert!(paths(b"file://nopath\nfile:///a%2\nfile:///a%zz\n/etc/hosts\n").is_empty());
    }
}
