//! Remote Desktop (RDP), on the IronRDP library: Windows, and xrdp or
//! gnome-remote-desktop on Linux. Always inside TLS; the password goes with
//! network level authentication where the server has it.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ironrdp::cliprdr::backend::{ClipboardMessage, CliprdrBackend};
use ironrdp::cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
    FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
};
use ironrdp::cliprdr::{CliprdrClient, CliprdrSvcMessages};
use ironrdp::connector::connection_activation::ConnectionActivationState;
use ironrdp::connector::sspi::generator::NetworkRequest;
use ironrdp::connector::{
    self, ClientConnector, ConnectionOutcome, ConnectorErrorKind, ConnectorResult, Credentials,
    DesktopSize, Sequence as _,
};
use ironrdp::core::{WriteBuf, encode_vec, impl_as_any};
use ironrdp::displaycontrol::client::DisplayControlClient;
use ironrdp::displaycontrol::pdu::MonitorLayoutEntry;
use ironrdp::dvc::DrdynvcClient;
use ironrdp::graphics::image_processing::PixelFormat;
use ironrdp::input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp::pdu::gcc::{ConnectionType, KeyboardType, RdpVersion};
use ironrdp::pdu::mcs::{McsMessage, SendDataIndication, decode_send_data_indication};
use ironrdp::pdu::rdp::capability_sets::{InputFlags, MajorPlatformType, RailSupportLevel};
use ironrdp::pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp::pdu::rdp::finalization_messages::FontPdu;
use ironrdp::pdu::rdp::headers::{
    CompressionFlags, ShareControlHeader, ShareControlPdu, ShareDataHeader, ShareDataPdu,
    ShareDataPduType, decode_share_control,
};
use ironrdp::pdu::x224::X224;
use ironrdp::session::image::DecodedImage;
use ironrdp::session::{
    ActiveStage, ActiveStageBuilder, ActiveStageOutput, GracefulDisconnectReason,
};
use ironrdp_tokio::{FramedWrite, NetworkClient, TokioFramed};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::desktop::{self, Act, Area, Buttons, Desktop, Frame, Key, Named, Shape, Wire};
use crate::secrets::Secret;
use crate::{CloseReason, Error, Event, Input, Result, Session};

pub const PORT: u16 = 3389;

/// How long logging in may take.
const PATIENCE: Duration = Duration::from_secs(30);

/// Where the certificates the user accepted are kept: beside the profiles.
const KNOWN_FILE: &str = "known_desktops";

/// Who logs in, and the certificate already accepted.
#[derive(Debug, Clone)]
pub struct Login {
    /// The server's name, for its certificate.
    pub host: String,
    pub user: String,
    pub domain: Option<String>,
    pub password: Secret,
    /// The fingerprint of the certificate the user accepted for this server.
    pub known: Option<String>,
    /// The size to start with, in pixels.
    pub size: (u16, u16),
}

fn bad(what: impl std::fmt::Display) -> Error {
    Error::Desktop(what.to_string())
}

/// Every cause of an error, as one line.
fn chain(error: &dyn std::error::Error) -> String {
    let mut out = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        let cause_text = cause.to_string();
        if !out.contains(&cause_text) {
            out += &format!(": {cause_text}");
        }
        next = cause.source();
    }
    out
}

fn connector_error(user: &str, error: connector::ConnectorError) -> Error {
    match error.kind() {
        // What comes of a wrong password, or of an account that may not.
        ConnectorErrorKind::Credssp(_) | ConnectorErrorKind::AccessDenied => {
            Error::Auth(user.to_owned())
        }
        _ => bad(chain(&error)),
    }
}

/// SHA-256 of a certificate, as it is shown and kept.
fn fingerprint(certificate: &[u8]) -> String {
    let bytes = Sha256::digest(certificate);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join(":")
}

/// The accepted certificate of `server`, a name chosen by the caller.
fn known(text: &str, server: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.rsplit_once(' '))
        .find_map(|(name, fingerprint)| (name == server).then(|| fingerprint.to_owned()))
}

/// `text` with `fingerprint` as the accepted certificate of `server`.
fn with_known(text: &str, server: &str, fingerprint: &str) -> String {
    let others = text.lines().filter(|line| {
        !line.is_empty() && line.rsplit_once(' ').is_none_or(|(name, _)| name != server)
    });
    others.map(|line| format!("{line}\n")).collect::<String>()
        + &format!("{server} {fingerprint}\n")
}

/// The certificate accepted for `server` before, if any.
pub fn accepted(server: &str) -> Option<String> {
    known(&std::fs::read_to_string(known_path()?).ok()?, server)
}

/// Accept `fingerprint` for `server` from now on.
pub fn accept(server: &str, fingerprint: &str) -> Result<()> {
    let path = known_path().ok_or_else(|| bad("this system has no configuration directory"))?;
    let text = match std::fs::read_to_string(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        text => text.unwrap_or_default(),
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(std::fs::write(path, with_known(&text, server, fingerprint))?)
}

fn known_path() -> Option<PathBuf> {
    crate::ProfileFile::default_path().map(|path| path.with_file_name(KNOWN_FILE))
}

/// Kerberos servers are not asked: NTLM inside TLS does without them.
struct NoNetwork;

impl NetworkClient for NoNetwork {
    async fn send(&mut self, _request: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        Err(ironrdp::connector::general_err!("Kerberos is not supported"))
    }
}

#[expect(deprecated, reason = "a literal must name every field")]
fn config(login: &Login) -> connector::Config {
    let (width, height) =
        MonitorLayoutEntry::adjust_display_size(login.size.0.into(), login.size.1.into());
    connector::Config {
        credentials: Credentials::UsernamePassword {
            username: login.user.clone(),
            password: login.password.expose().to_owned(),
        },
        domain: login.domain.clone(),
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        // US: `scancode` counts on it. Text goes as text where that works.
        keyboard_layout: 0x409,
        keyboard_functional_keys_count: 12,
        connection_type: ConnectionType::Lan,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: DesktopSize { width: width as u16, height: height as u16 },
        monitor_layout: None,
        bitmap: None,
        client_build: 0,
        // Not the computer's name: the server need not know it.
        client_name: "wharfterm".to_owned(),
        client_dir: String::new(),
        platform: if cfg!(windows) {
            MajorPlatformType::WINDOWS
        } else if cfg!(target_os = "macos") {
            MajorPlatformType::MACINTOSH
        } else {
            MajorPlatformType::UNIX
        },
        enable_server_pointer: true,
        request_data: None,
        autologon: !login.password.expose().is_empty(),
        enable_audio_playback: false,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: None,
        compression_type: Some(ironrdp::pdu::rdp::client_info::CompressionType::Rdp61),
        // The window draws the pointer.
        pointer_software_rendering: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
        rdp_version: RdpVersion::V5_PLUS,
        performance_flags: PerformanceFlags::default(),
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        hardware_id: None,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
    }
}

/// Begin on `wire`, a fresh connection, which an error uses up.
/// [`Error::Certificate`]: the user must say whether that is the server;
/// [`Error::Auth`]: not with this password.
pub async fn connect(wire: Box<dyn Wire>, login: &Login) -> Result<(Session, Desktop)> {
    // The library's futures cannot move between threads: they get one of
    // their own. Not tokio's, which would hold up the end of the program.
    let (login, runtime) = (login.clone(), tokio::runtime::Handle::current());
    let (done, connected) = tokio::sync::oneshot::channel();
    std::thread::Builder::new().name("rdp-login".into()).spawn(move || {
        let result = runtime.block_on(async {
            match tokio::time::timeout(PATIENCE, begin(wire, &login)).await {
                Ok(result) => result,
                Err(_) => Err(Error::Timeout(login.host.clone())),
            }
        });
        let _ = done.send(result);
    })?;
    connected.await.map_err(bad)?
}

async fn begin(wire: Box<dyn Wire>, login: &Login) -> Result<(Session, Desktop)> {
    let clipboard = Clipboard::default();
    let (wants, wanted) = mpsc::unbounded_channel();
    let backend = Backend { clipboard: clipboard.clone(), wants };
    let mut connector = ClientConnector::new(config(login), SocketAddr::from(([127, 0, 0, 1], 0)))
        .with_static_channel(
            DrdynvcClient::new()
                .with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new()))),
        )
        .with_static_channel(CliprdrClient::new(Box::new(backend)));
    let mut framed = TokioFramed::new(wire);
    let begun = ironrdp_tokio::connect_begin(&mut framed, &mut connector).await;
    let begun = begun.map_err(|e| connector_error(&login.user, e))?;

    let (wire, leftover) = framed.into_inner();
    if !leftover.is_empty() {
        return Err(bad("the RDP server spoke before it was encrypted"));
    }
    // A certificate nobody vouches for is good if the user said so before.
    let refused = Arc::new(Mutex::new(None));
    let (seen, known) = (refused.clone(), login.known.clone());
    let check = move |certificate: &[u8], _: &str, _: &str| {
        let found = fingerprint(certificate);
        let fine = known.as_ref() == Some(&found);
        if !fine {
            *seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(found);
        }
        fine
    };
    let upgrade = ironrdp_tls::upgrade_with_certificate_validation_callback(
        wire,
        &login.host,
        Arc::new(check),
    );
    let (wire, certificate) = match upgrade.await {
        Ok(upgraded) => upgraded,
        Err(error) => {
            let refused = refused.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
            return Err(match refused {
                Some(fingerprint) => {
                    Error::Certificate { fingerprint, changed: login.known.is_some() }
                }
                None => error.into(),
            });
        }
    };
    let key = ironrdp_tls::extract_tls_server_public_key(&certificate)
        .ok_or_else(|| bad("the RDP server's certificate has no usable key"))?
        .to_vec();
    let upgraded = ironrdp_tokio::mark_as_upgraded(begun, &mut connector);
    let wire: Box<dyn Wire> = Box::new(wire);
    let mut framed = TokioFramed::new(wire);
    let done = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut framed,
        &mut NoNetwork,
        login.host.clone().into(),
        key,
        None,
    )
    .await
    .and_then(ConnectionOutcome::into_connected)
    .map_err(|e| connector_error(&login.user, e))?;

    let mut frame = Frame::default();
    frame.name = login.host.clone();
    let size = done.desktop_size;
    frame.resize(size.width.into(), size.height.into())?;
    let (desktop, acts) = Desktop::new(frame);
    let (session, backend) = Session::channel();
    let stage = ActiveStageBuilder {
        static_channels: done.static_channels,
        user_channel_id: done.user_channel_id,
        io_channel_id: done.io_channel_id,
        message_channel_id: done.message_channel_id,
        share_id: done.share_id,
        compression_type: done.compression_type,
        enable_server_pointer: done.enable_server_pointer,
        pointer_software_rendering: done.pointer_software_rendering,
    }
    .build();
    clipboard.locked().desktop = Some(desktop.clone());
    let mut running = Running {
        framed,
        stage,
        image: DecodedImage::new(PixelFormat::RgbA32, size.width, size.height),
        activation: done.activation_factory,
        desktop: desktop.clone(),
        clipboard,
        keys: Keys { unicode: done.input_flags.contains(InputFlags::UNICODE), ..Keys::default() },
        resize: None,
        news: backend.events.clone(),
    };
    let mut input = backend.input;
    let runtime = tokio::runtime::Handle::current();
    std::thread::Builder::new().name("rdp".into()).spawn(move || {
        runtime.block_on(async move {
            let closing = async {
                while let Some(input) = input.recv().await {
                    if input == Input::Close {
                        return true;
                    }
                }
                false
            };
            let (reason, asked) = tokio::select! {
                reason = running.run(acts, wanted) => (reason, false),
                asked = closing => (CloseReason::Normal, asked),
            };
            // Let the server know, but do not wait for it.
            if asked && let Ok(outputs) = running.stage.graceful_shutdown() {
                let goodbye = running.obey(outputs);
                let _ = tokio::time::timeout(Duration::from_secs(1), goodbye).await;
            }
            let _ = backend.events.send(Event::Closed(reason)).await;
        });
    })?;
    Ok((session, desktop))
}

struct Running {
    framed: TokioFramed<Box<dyn Wire>>,
    stage: ActiveStage,
    image: DecodedImage,
    activation: connector::connection_activation::ConnectionActivationFactory,
    desktop: Desktop,
    clipboard: Clipboard,
    keys: Keys,
    /// The size asked for, until the screen has it: how often the server was
    /// told, and when again. It does not listen while someone logs in.
    resize: Option<Wanted>,
    news: mpsc::Sender<Event>,
}

/// A message that came while the screen started over.
type Kept = (ironrdp::pdu::Action, Vec<u8>);
/// The most of them to keep.
const MOST_KEPT: usize = 1024;

/// What a message is to a screen that starts over.
enum Starting {
    /// Part of it.
    Part,
    /// Part of it, but compressed, which the library does not expect there.
    /// Only the last one, the font map, has to be known: a plain one.
    Packed(Option<Vec<u8>>),
    /// Something else, for later: xrdp does not wait.
    Other,
}

fn starting(action: ironrdp::pdu::Action, bytes: &[u8], channel: u16) -> Starting {
    if action != ironrdp::pdu::Action::X224 {
        return Starting::Other;
    }
    let Ok(message) = decode_send_data_indication(bytes) else { return Starting::Part };
    if message.channel_id != channel {
        return Starting::Other;
    }
    let initiator_id = message.initiator_id;
    let Ok(message) = decode_share_control(message) else { return Starting::Part };
    let ShareControlPdu::Data(data) = message.pdu else { return Starting::Part };
    match data.share_data_pdu {
        ShareDataPdu::Compressed { pdu_type: ShareDataPduType::FontMap, .. } => {
            let plain = ShareControlHeader {
                share_control_pdu: ShareControlPdu::Data(ShareDataHeader {
                    share_data_pdu: ShareDataPdu::FontMap(FontPdu::default()),
                    stream_priority: data.stream_priority,
                    compression_flags: CompressionFlags::empty(),
                    compression_type: data.compression_type,
                }),
                pdu_source: message.pdu_source,
                share_id: message.share_id,
            };
            let plain = encode_vec(&plain).and_then(|plain| {
                let user_data = plain.into();
                let message = SendDataIndication { initiator_id, channel_id: channel, user_data };
                encode_vec(&X224(McsMessage::SendDataIndication(message)))
            });
            Starting::Packed(plain.ok())
        }
        ShareDataPdu::Compressed {
            pdu_type:
                ShareDataPduType::Synchronize
                | ShareDataPduType::Control
                | ShareDataPduType::MonitorLayoutPdu,
            ..
        } => Starting::Packed(None),
        ShareDataPdu::Synchronize(_)
        | ShareDataPdu::Control(_)
        | ShareDataPdu::FontMap(_)
        | ShareDataPdu::MonitorLayout(_)
        | ShareDataPdu::StatusInfoPdu(_)
        | ShareDataPdu::ServerSetErrorInfo(_) => Starting::Part,
        _ => Starting::Other,
    }
}

/// How long a server gets to take note of a new clipboard.
const COPYING: Duration = Duration::from_millis(100);

struct Wanted {
    size: (u32, u32),
    scale: Option<u32>,
    told: u32,
    next: tokio::time::Instant,
}

/// How often a size is asked for before the server's own is kept.
const RESIZE_TRIES: u32 = 8;

impl Running {
    async fn run(
        &mut self,
        mut acts: mpsc::UnboundedReceiver<Act>,
        mut wanted: mpsc::UnboundedReceiver<ClipboardMessage>,
    ) -> CloseReason {
        loop {
            let again = self.resize.as_ref().map(|wanted| wanted.next);
            let again = async {
                match again {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let result = tokio::select! {
                () = again => Ok(true),
                read = self.framed.read_pdu() => match read {
                    Ok((action, frame)) => {
                        let at = self.framed.last_read_at();
                        match self.stage.process(&mut self.image, action, &frame, at) {
                            Ok(outputs) => self.obey(outputs).await,
                            Err(error) => Err(bad(chain(&error))),
                        }
                    }
                    Err(error) => Err(error.into()),
                },
                done = desktop::next_acts(&mut acts) => match done {
                    Some(done) => self.act(done).await,
                    None => return CloseReason::Normal,
                },
                // The sender lives in the channel, as long as the stage.
                Some(message) = wanted.recv() => self.clip(message).await,
            };
            let result = match result {
                Ok(true) => self.try_resize().await,
                Ok(false) => return CloseReason::Normal,
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                return CloseReason::Error(error.to_string());
            }
        }
    }

    async fn send(&mut self, bytes: &[u8]) -> Result<()> {
        if !bytes.is_empty() {
            self.framed.write_all(bytes).await?;
        }
        Ok(())
    }

    /// Do what came out of the server's message; false when it was the last.
    async fn obey(&mut self, outputs: Vec<ActiveStageOutput>) -> Result<bool> {
        let mut news = false;
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(bytes) => self.send(&bytes).await?,
                ActiveStageOutput::GraphicsUpdate(at) => {
                    let (left, top) = (usize::from(at.left), usize::from(at.top));
                    let (w, h) = (self.image.width().into(), self.image.height().into());
                    let right = (usize::from(at.right) + 1).min(w);
                    let bottom = (usize::from(at.bottom) + 1).min(h);
                    if left < right && top < bottom {
                        let area = Area::new(left, top, right - left, bottom - top);
                        self.desktop.frame().put_from(area, self.image.data());
                        news = true;
                    }
                }
                ActiveStageOutput::PointerDefault => {
                    self.desktop.frame().shape = None;
                    news = true;
                }
                ActiveStageOutput::PointerHidden => {
                    self.desktop.frame().shape = Some(Arc::default());
                    news = true;
                }
                ActiveStageOutput::PointerBitmap(pointer) => {
                    let shape = Shape {
                        w: pointer.width.into(),
                        h: pointer.height.into(),
                        hot: (pointer.hotspot_x.into(), pointer.hotspot_y.into()),
                        pixels: pointer.bitmap_data.clone(),
                    };
                    self.desktop.frame().shape = Some(Arc::new(shape));
                    news = true;
                }
                ActiveStageOutput::DeactivateAll => {
                    for (action, bytes) in self.reactivate().await? {
                        let outputs = self.stage.process(&mut self.image, action, &bytes, None);
                        let outputs = outputs.map_err(|e| bad(chain(&e)))?;
                        if !Box::pin(self.obey(outputs)).await? {
                            return Ok(false);
                        }
                    }
                    news = true;
                }
                ActiveStageOutput::Terminate(reason) => {
                    let GracefulDisconnectReason::Other(why) = reason else { return Ok(false) };
                    self.desktop.frame().farewell = Some(why.clone());
                    return Err(Error::Desktop(why));
                }
                ActiveStageOutput::ServerRedirection(_) => {
                    return Err(bad(
                        "the RDP server sent us to another one, which Wharfterm cannot follow",
                    ));
                }
                _ => {}
            }
        }
        if news {
            // Full: it is about to look anyway.
            let _ = self.news.try_send(Event::Data(Vec::new()));
        }
        Ok(true)
    }

    /// The server starts its screen over, mostly for a new size.
    /// Returns what else came meanwhile, for the new screen.
    async fn reactivate(&mut self) -> Result<Vec<Kept>> {
        let mut kept = Vec::new();
        let mut activation = self.activation.create();
        let mut buf = WriteBuf::new();
        loop {
            buf.clear();
            let written = if activation.next_pdu_hint().is_none() {
                activation.step_no_input(&mut buf)
            } else {
                let (action, bytes) = self.framed.read_pdu().await?;
                let at = self.framed.last_read_at();
                match starting(action, &bytes, activation.io_channel_id()) {
                    Starting::Part => activation.step(&bytes, at, &mut buf),
                    Starting::Packed(last) => {
                        // What is packed next builds on it, so the session
                        // must unpack it, and may think of it what it likes.
                        let _ = self.stage.process(&mut self.image, action, &bytes, at);
                        match last {
                            Some(last) => activation.step(&last, at, &mut buf),
                            None => continue,
                        }
                    }
                    Starting::Other => {
                        if kept.len() < MOST_KEPT {
                            kept.push((action, bytes.to_vec()));
                        }
                        continue;
                    }
                }
            };
            let written = written.map_err(|e| bad(chain(&e)))?;
            if written.size().is_some() {
                self.framed.write_all(buf.filled()).await?;
            }
            if let ConnectionActivationState::Finalized {
                desktop_size,
                share_id,
                enable_server_pointer,
                pointer_software_rendering,
                static_channel_chunk_size,
                ..
            } = activation.connection_activation_state()
            {
                let (width, height) = (desktop_size.width, desktop_size.height);
                self.image = DecodedImage::new(PixelFormat::RgbA32, width, height);
                self.desktop.frame().resize(width.into(), height.into())?;
                let good = self.stage.reactivate(
                    activation.io_channel_id(),
                    activation.user_channel_id(),
                    share_id,
                    enable_server_pointer,
                    pointer_software_rendering,
                    static_channel_chunk_size,
                );
                return match good {
                    true => Ok(kept),
                    false => {
                        Err(bad("the RDP server changed its screen in a way that makes no sense"))
                    }
                };
            }
        }
    }

    async fn act(&mut self, acts: Vec<Act>) -> Result<bool> {
        let mut operations = Vec::new();
        for act in acts {
            match act {
                Act::Copied(text) => {
                    self.clipboard.locked().offered = Some(text);
                    self.clip(ClipboardMessage::SendInitiateCopy(offer())).await?;
                    // The keys that paste it come next, and go another way
                    // through the server.
                    tokio::time::sleep(COPYING).await;
                }
                Act::Resize { width, height, scale } => {
                    let size = MonitorLayoutEntry::adjust_display_size(width.into(), height.into());
                    // What the protocol takes; 100 need not be said.
                    let scale = (101..=500).contains(&scale).then_some(scale.into());
                    let next = tokio::time::Instant::now();
                    self.resize = Some(Wanted { size, scale, told: 0, next });
                }
                act => self.keys.operations(act, &mut operations),
            }
        }
        let events = self.keys.held.apply(operations);
        let outputs = self.stage.process_fastpath_input(&mut self.image, &events);
        self.obey(outputs.map_err(|e| bad(chain(&e)))?).await
    }

    /// Tell the server the size asked for once it can be told.
    async fn try_resize(&mut self) -> Result<()> {
        let ready = self.stage.display_control_ready() == Some(true);
        if ready {
            self.desktop.frame().resizable = true;
        }
        let Some(wanted) = &mut self.resize else { return Ok(()) };
        let now = tokio::time::Instant::now();
        if now < wanted.next {
            return Ok(());
        }
        wanted.next = now + Duration::from_secs(1);
        if !ready {
            // It may still come, or never.
            return Ok(());
        }
        let ((width, height), scale) = (wanted.size, wanted.scale);
        wanted.told += 1;
        let same = {
            let frame = self.desktop.frame();
            (frame.width, frame.height) == (width as usize, height as usize)
        };
        if same || wanted.told > RESIZE_TRIES {
            self.resize = None;
            return Ok(());
        }
        match self.stage.encode_resize(width, height, scale, None) {
            Some(bytes) => self.send(&bytes.map_err(|e| bad(chain(&e)))?).await,
            None => Ok(()),
        }
    }

    /// Say something on the clipboard's channel.
    async fn clip(&mut self, message: ClipboardMessage) -> Result<bool> {
        let Some(channel) = self.stage.get_svc_processor_mut::<CliprdrClient>() else {
            return Ok(true);
        };
        let first = matches!(&message, ClipboardMessage::SendInitiateCopy(list) if list.is_empty());
        if !channel.is_ready() && !first {
            return Ok(true);
        }
        let messages = match message {
            ClipboardMessage::SendInitiateCopy(formats) => channel.initiate_copy(&formats),
            ClipboardMessage::SendInitiatePaste(format) => channel.initiate_paste(format),
            ClipboardMessage::SendFormatData(data) => channel.submit_format_data(data),
            _ => return Ok(true),
        };
        // A clipboard that fails is not worth the session.
        let Ok(messages) = messages else { return Ok(true) };
        let messages: CliprdrSvcMessages<_> = messages;
        let bytes = self.stage.process_svc_processor_messages(messages);
        self.send(&bytes.map_err(|e| bad(chain(&e)))?).await?;
        Ok(true)
    }
}

/// The clipboard on both sides, as text.
#[derive(Clone, Default)]
struct Clipboard(Arc<Mutex<Clip>>);

#[derive(Default)]
struct Clip {
    /// What was copied here.
    offered: Option<String>,
    desktop: Option<Desktop>,
}

impl Clipboard {
    fn locked(&self) -> MutexGuard<'_, Clip> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn offer() -> Vec<ClipboardFormat> {
    vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]
}

struct Backend {
    clipboard: Clipboard,
    /// What to say on the channel.
    wants: mpsc::UnboundedSender<ClipboardMessage>,
}

impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Backend")
    }
}

impl_as_any!(Backend);

impl CliprdrBackend for Backend {
    fn max_message_size(&self) -> Option<usize> {
        Some(64 << 20)
    }

    fn temporary_directory(&self) -> &str {
        ""
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {
        // Nothing is offered until something is pasted there.
        let _ = self.wants.send(ClipboardMessage::SendInitiateCopy(Vec::new()));
    }

    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        if formats.iter().any(|format| format.id() == ClipboardFormatId::CF_UNICODETEXT) {
            let paste = ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT);
            let _ = self.wants.send(paste);
        }
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let text = self.clipboard.locked().offered.clone();
        let text = text.filter(|_| request.format == ClipboardFormatId::CF_UNICODETEXT);
        let answer = match text {
            Some(text) => {
                let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
                FormatDataResponse::new_unicode_string(&text)
            }
            None => FormatDataResponse::new_error(),
        };
        let _ = self.wants.send(ClipboardMessage::SendFormatData(answer));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if response.is_error() {
            return;
        }
        if let (Ok(text), Some(desktop)) =
            (response.to_unicode_string(), &self.clipboard.locked().desktop)
        {
            desktop.frame().copied = Some(text.replace("\r\n", "\n"));
        }
    }

    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}

    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}

    fn on_lock(&mut self, _: LockDataId) {}

    fn on_unlock(&mut self, _: LockDataId) {}
}

/// Turns acts into what RDP calls them.
#[derive(Default)]
struct Keys {
    held: Database,
    buttons: Buttons,
    /// Ctrl, Alt, Super and Shift that are down.
    modifiers: BTreeSet<u16>,
    /// The server takes text as text.
    unicode: bool,
}

const SHIFT: u16 = 0x2a;

impl Keys {
    fn operations(&mut self, act: Act, out: &mut Vec<Operation>) {
        match act {
            Act::Mouse { x, y, buttons } => {
                out.push(Operation::MouseMove(MousePosition { x, y }));
                let was = std::mem::replace(&mut self.buttons, buttons);
                for (before, now, button) in [
                    (was.left, buttons.left, MouseButton::Left),
                    (was.middle, buttons.middle, MouseButton::Middle),
                    (was.right, buttons.right, MouseButton::Right),
                ] {
                    match (before, now) {
                        (false, true) => out.push(Operation::MouseButtonPressed(button)),
                        (true, false) => out.push(Operation::MouseButtonReleased(button)),
                        _ => {}
                    }
                }
            }
            Act::Wheel { x, y, right, down } => {
                out.push(Operation::MouseMove(MousePosition { x, y }));
                for (is_vertical, steps) in [(true, -down), (false, right)] {
                    if steps != 0 {
                        let rotation_units = steps.clamp(-2, 2) * 120;
                        let wheel = WheelRotations { is_vertical, rotation_units };
                        out.push(Operation::WheelRotations(wheel));
                    }
                }
            }
            Act::Key { key, down } => self.key(key, down, out),
            Act::Copied(_) | Act::Resize { .. } => {}
        }
    }

    fn key(&mut self, key: Key, down: bool, out: &mut Vec<Operation>) {
        let turn = |code: u16, down: bool| match down {
            true => Operation::KeyPressed(Scancode::from_u16(code)),
            false => Operation::KeyReleased(Scancode::from_u16(code)),
        };
        match key {
            Key::Named(named) => {
                let code = named_code(named);
                if matches!(named, Named::Shift | Named::Ctrl | Named::Alt | Named::Super) {
                    match down {
                        true => self.modifiers.insert(code),
                        false => self.modifiers.remove(&code),
                    };
                }
                out.push(turn(code, down));
            }
            Key::Char(c) => {
                let code = us_code(c);
                // With Ctrl and such it is a key that counts, not a letter.
                let shortcut = self.modifiers.iter().any(|code| *code != SHIFT);
                match code {
                    Some((code, _)) if shortcut => out.push(turn(code, down)),
                    Some((code, shifted)) if !self.unicode => {
                        // The layouts may differ in what needs Shift.
                        let held = self.modifiers.contains(&SHIFT);
                        if held != shifted {
                            out.push(turn(SHIFT, shifted));
                        }
                        out.push(turn(code, down));
                        if held != shifted {
                            out.push(turn(SHIFT, held));
                        }
                    }
                    _ if down => out.push(Operation::UnicodeKeyPressed(c)),
                    _ => out.push(Operation::UnicodeKeyReleased(c)),
                }
            }
        }
    }
}

fn named_code(named: Named) -> u16 {
    match named {
        Named::Enter => 0x1c,
        Named::Tab => 0x0f,
        Named::Backspace => 0x0e,
        Named::Escape => 0x01,
        Named::Insert => 0xe052,
        Named::Delete => 0xe053,
        Named::Home => 0xe047,
        Named::End => 0xe04f,
        Named::PageUp => 0xe049,
        Named::PageDown => 0xe051,
        Named::Left => 0xe04b,
        Named::Right => 0xe04d,
        Named::Up => 0xe048,
        Named::Down => 0xe050,
        Named::F(n @ 1..=10) => 0x3a + u16::from(n),
        Named::F(11) => 0x57,
        Named::F(12) => 0x58,
        Named::F(n @ 13..=23) => 0x57 + u16::from(n),
        Named::F(_) => 0x76,
        Named::Shift => SHIFT,
        Named::Ctrl => 0x1d,
        Named::Alt => 0x38,
        Named::Super => 0xe05b,
        Named::PrintScreen => 0xe037,
    }
}

/// The key that types `c` on a US keyboard, and whether with Shift.
fn us_code(c: char) -> Option<(u16, bool)> {
    const ROWS: [(u16, &str, &str); 4] = [
        (0x02, "1234567890-=", "!@#$%^&*()_+"),
        (0x10, "qwertyuiop[]", "QWERTYUIOP{}"),
        (0x1e, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (0x2b, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    ];
    if c == ' ' {
        return Some((0x39, false));
    }
    ROWS.iter().find_map(|(first, plain, shifted)| {
        let at = |keys: &str| keys.chars().position(|key| key == c).map(|at| first + at as u16);
        at(plain).map(|code| (code, false)).or_else(|| at(shifted).map(|code| (code, true)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(host: &str, user: &str, password: &str, known: Option<&str>) -> Login {
        let (host, user, known) = (host.into(), user.into(), known.map(str::to_owned));
        let password = Secret::new(password);
        Login { host, user, password, known, domain: None, size: (1024, 768) }
    }

    /// The window opens sessions from a task: connecting must be able to be one.
    #[tokio::test]
    async fn connecting_can_be_a_task() {
        let (near, far) = tokio::io::duplex(64);
        drop(far);
        let opening = tokio::spawn(async move {
            connect(Box::new(near), &login("h", "", "", None)).await.map(|_| ())
        });
        assert!(opening.await.unwrap().is_err());
    }

    #[test]
    fn keys_go_as_text_or_as_us_keys() {
        assert_eq!((us_code('a'), us_code('A')), (Some((0x1e, false)), Some((0x1e, true))));
        assert_eq!((us_code('='), us_code('?')), (Some((0x0d, false)), Some((0x35, true))));
        assert_eq!((us_code('\\'), us_code('z')), (Some((0x2b, false)), Some((0x2c, false))));
        assert_eq!((us_code('`'), us_code('é')), (Some((0x29, false)), None));
        assert_eq!((named_code(Named::F(10)), named_code(Named::F(13))), (0x44, 0x64));

        let press = |keys: &mut Keys, key: Key| {
            let mut out = Vec::new();
            keys.operations(Act::Key { key, down: true }, &mut out);
            format!("{out:?}")
        };
        let mut keys = Keys { unicode: true, ..Keys::default() };
        assert!(press(&mut keys, Key::Char('a')).contains("UnicodeKeyPressed('a')"));
        press(&mut keys, Key::Named(Named::Ctrl));
        assert!(press(&mut keys, Key::Char('a')).contains("[KeyPressed(Scancode { code: 30"));
        // Without text, `A` borrows the Shift that is not held.
        let mut keys = Keys::default();
        let typed = press(&mut keys, Key::Char('A'));
        assert_eq!(typed.matches("code: 42").count(), 2, "{typed}");
        assert_eq!(press(&mut keys, Key::Char('a')).matches("code: 42").count(), 0);
    }

    #[test]
    fn accepted_certificates_are_kept_by_server() {
        let text = with_known("", "a:3389", "11:22");
        let text = with_known(&text, "b:3389 via gw", "33");
        assert_eq!(known(&text, "a:3389").as_deref(), Some("11:22"));
        assert_eq!(known(&text, "b:3389 via gw").as_deref(), Some("33"));
        assert_eq!(known(&text, "b:3389"), None);
        let text = with_known(&text, "a:3389", "44");
        assert_eq!((known(&text, "a:3389").as_deref(), text.lines().count()), (Some("44"), 2));
    }

    /// A real server: `WHARFTERM_RDP=host:port`, `WHARFTERM_RDP_USER`,
    /// `WHARFTERM_RDP_PASSWORD`.
    #[tokio::test]
    #[ignore = "needs an RDP server"]
    async fn a_real_server_shows_its_screen() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name}"));
        let (address, user, password) =
            (var("WHARFTERM_RDP"), var("WHARFTERM_RDP_USER"), var("WHARFTERM_RDP_PASSWORD"));
        let open = async |known: Option<&str>, password: &str| {
            let wire = tokio::net::TcpStream::connect(&address).await.unwrap();
            let host = address.split(':').next().unwrap();
            connect(Box::new(wire), &login(host, &user, password, known)).await
        };
        let Err(Error::Certificate { fingerprint, changed: false }) = open(None, &password).await
        else {
            panic!("a certificate nobody knows")
        };
        assert!(matches!(
            open(Some("11:22"), &password).await,
            Err(Error::Certificate { changed: true, .. })
        ));
        // With network level authentication the login comes first.
        let nla = std::env::var("WHARFTERM_RDP_NLA").is_ok();
        if nla {
            let wrong = open(Some(&fingerprint), "wrong").await.map(|_| ());
            assert!(matches!(wrong, Err(Error::Auth(_))), "{wrong:?}");
        }
        let (mut session, desktop) = open(Some(&fingerprint), &password).await.unwrap();
        desktop.act(Act::Resize { width: 900, height: 700, scale: 100 });
        // That one shares a screen, which keeps its size.
        let mut resized = nla;
        for _ in 0..80 {
            let waiting = Duration::from_millis(250);
            match tokio::time::timeout(waiting, session.next_event()).await {
                Ok(Some(Event::Closed(reason))) => panic!("{reason:?}"),
                Ok(None) => panic!("gone"),
                _ => {}
            }
            let frame = desktop.frame();
            resized |= frame.width == 900;
            let bright = frame.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 40).count();
            if resized && bright > 1000 {
                eprintln!("{} x {}, {bright} bright", frame.width, frame.height);
                return;
            }
        }
        panic!("no picture in time; resized: {resized}");
    }
}
