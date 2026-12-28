use super::{PAIRING_PREFIX, PORT, display::Command, read_json, write_json};
use anyhow::{Context, Result, ensure};
use rune::Waker;
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

mod window;

#[derive(Deserialize)]
pub struct Pairing {
    host: Ipv4Addr,
    port: u16,
    pin: String,
    token: String,
}

impl Pairing {
    pub fn parse(code: &str) -> Result<Self> {
        let invalid = "Use a current Remote Control link or QR from the other PC.";
        ensure!(code.len() <= 512, "{invalid}");
        let data = code.strip_prefix(PAIRING_PREFIX).context(invalid)?;
        let pairing: Self = serde_json::from_str(data).map_err(|_| anyhow::anyhow!("{invalid}"))?;
        ensure!(
            (pairing.host.is_private() || pairing.host.is_link_local())
                && pairing.port == PORT
                && valid_hex(&pairing.pin, 64)
                && valid_hex(&pairing.token, 48),
            "{invalid}"
        );
        Ok(pairing)
    }

    pub fn matches(&self, code: &str) -> bool {
        Self::parse(code).is_ok_and(|own| own.token == self.token)
    }
}

pub fn run_link(code: &str) -> Result<()> {
    let pairing = Pairing::parse(code)?;
    ensure!(std::net::UdpSocket::bind((pairing.host, 0)).is_err(), "Use a Remote Control link from another PC.");
    window::open(pairing, Arc::new(Shared::default()))
}

fn valid_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub struct Viewer {
    shared: Arc<Shared>,
}

impl Viewer {
    pub fn open(pairing: Pairing, waker: Waker) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let controller = shared.clone();
        thread::Builder::new()
            .name("molo-remote-viewer".into())
            .spawn(move || {
                let result = window::open(pairing, controller.clone());
                let mut view = controller.view.lock().unwrap();
                view.closed = true;
                if let Err(error) = result {
                    view.status = format!("{error:#}");
                }
                controller.pending.notify_one();
                drop(view);
                waker();
            })?;
        Ok(Self { shared })
    }

    pub fn ended(&self) -> Option<String> {
        let view = self.shared.view.lock().unwrap();
        view.closed.then(|| view.status.clone())
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.shared.view.lock().unwrap().closed = true;
        self.shared.pending.notify_one();
    }
}

#[derive(Default)]
struct Shared {
    view: Mutex<View>,
    pending: Condvar,
}

struct View {
    closed: bool,
    status: String,
    displays: Vec<Monitor>,
    selected: String,
    target: Option<String>,
    frame: Option<Arc<window::Image>>,
    ready: bool,
    input: VecDeque<Command>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            closed: false,
            status: "Connecting to Windows…".into(),
            displays: Vec::new(),
            selected: String::new(),
            target: None,
            frame: None,
            ready: false,
            input: VecDeque::new(),
        }
    }
}

impl View {
    fn release(&mut self) {
        self.input.clear();
        self.input.push_back(Command::Release);
    }
}

impl Shared {
    fn send(&self, command: Command) -> bool {
        let mut view = self.view.lock().unwrap();
        if !view.ready || view.closed {
            return false;
        }
        if matches!(command, Command::Move { .. })
            && matches!(view.input.back(), Some(Command::Move { .. }))
        {
            view.input.pop_back();
        }
        if view.input.len() >= 256 {
            view.release();
        }
        view.input.push_back(command);
        self.pending.notify_one();
        true
    }

    fn release(&self) {
        self.view.lock().unwrap().release();
        self.pending.notify_one();
    }
}

#[derive(Debug)]
struct PinnedCertificate {
    pin: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedCertificate {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        let pin = super::hex(&Sha256::digest(end_entity.as_ref()));
        if bool::from(self.pin.as_bytes().ct_eq(pin.as_bytes())) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Monitor {
    id: String,
    name: String,
}

#[derive(Deserialize, Serialize)]
struct Frame {
    monitors: Vec<Monitor>,
    selected: String,
    jpeg: usize,
    #[serde(default)]
    unchanged: bool,
    #[serde(default, rename = "inputUnavailable")]
    input_unavailable: bool,
}

fn exchange(pairing: Pairing, shared: &Shared) -> Result<()> {
    let mut io = connect(&pairing, false)?;
    if shared.view.lock().unwrap().closed {
        return Ok(());
    }
    let device = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into());
    pair(&mut io, &pairing.token, &device)?;
    stream(&mut io, shared)
        .context("Remote Control ended. Close this window and get a new code to reconnect.")
}

fn connect(pairing: &Pairing, loopback: bool) -> Result<StreamOwned<ClientConnection, TcpStream>> {
    let host = if loopback { Ipv4Addr::LOCALHOST } else { pairing.host };
    let address = SocketAddr::from((host, pairing.port));
    let socket = TcpStream::connect_timeout(&address, Duration::from_secs(4)).context(
        "Could not reach the other PC. Check the local network and Remote Control pairing.",
    )?;
    // Connecting back to this PC would stream the viewer itself and feed pointer input back into it.
    ensure!(
        loopback || socket.local_addr()?.ip() != address.ip(),
        "Use a code from another PC."
    );
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(Duration::from_secs(4)))?;
    socket.set_write_timeout(Some(Duration::from_secs(4)))?;
    let provider = super::tls_provider();
    let verifier = PinnedCertificate {
        pin: pairing.pin.clone(),
        algorithms: provider.signature_verification_algorithms,
    };
    let config = ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    let tls = ClientConnection::new(Arc::new(config), ServerName::IpAddress(address.ip().into()))?;
    let mut io = StreamOwned::new(tls, socket);
    io.conn
        .complete_io(&mut io.sock)
        .context("Could not verify the other PC. Get a fresh Remote Control code.")?;
    Ok(io)
}

fn pair(io: &mut StreamOwned<ClientConnection, TcpStream>, token: &str, device: &str) -> Result<()> {
    write_json(
        io,
        &json!({"version": 1, "token": token, "device": device}),
    )?;
    io.flush()?;
    let hello: serde_json::Value = read_json(io)
        .context("Pairing failed. Get a fresh Remote Control code from the other PC.")?;
    ensure!(hello["ok"] == true, "Pairing was rejected.");
    if hello["nativeKeys"] != true {
        if write_json(io, &json!({"close": true})).is_ok() {
            let _ = io.flush();
        }
        anyhow::bail!("Update Molo Share on the other PC to use a Windows keyboard.");
    }
    io.sock.set_read_timeout(Some(super::STREAM_TIMEOUT))?;
    io.sock.set_write_timeout(Some(super::STREAM_TIMEOUT))?;
    Ok(())
}

pub(super) fn serve_browser(
    code: &str,
    loopback: bool,
    mut browser: molo_share_core::server::BrowserRemoteChannel,
) -> Result<()> {
    let pairing = Pairing::parse(code)?;
    let mut io = connect(&pairing, loopback)?;
    pair(&mut io, &pairing.token, "Web browser")?;
    browser.reply(r#"{"ready":true}"#.into(), Vec::new())?;
    while let Some(request) = browser.request() {
        let value: serde_json::Value = serde_json::from_str(&request)?;
        let request: super::Request = serde_json::from_value(value.clone())?;
        if request.close {
            break;
        }
        ensure!(request.input.len() <= 64, "Too many pending input events.");
        write_json(&mut io, &value)?;
        io.flush()?;
        let frame: Frame = read_json(&mut io)?;
        let jpeg = read_frame_image(&mut io, frame.jpeg)?;
        if browser.reply(serde_json::to_string(&frame)?, jpeg).is_err() {
            break;
        }
    }
    write_json(&mut io, &json!({"close": true}))?;
    io.flush()?;
    Ok(())
}

fn read_frame_image(io: &mut impl Read, length: usize) -> Result<Vec<u8>> {
    ensure!(length <= 4_194_304, "The other PC sent an oversized display frame.");
    let mut jpeg = vec![0; length];
    io.read_exact(&mut jpeg)?;
    Ok(jpeg)
}

struct ViewerTimer;

impl Drop for ViewerTimer {
    fn drop(&mut self) {
        unsafe { windows::Win32::Media::timeEndPeriod(1) };
    }
}

fn stream(io: &mut (impl Read + Write), shared: &Shared) -> Result<()> {
    // Default Windows timer granularity can round a 17 ms wait up to two 15.6 ms ticks.
    let _timer = (unsafe { windows::Win32::Media::timeBeginPeriod(1) } == 0)
        .then(|| ViewerTimer);
    // A rendezvous allows one transfer during decode, with no queue of stale images.
    thread::scope(|scope| {
        let (send, receive) = std::sync::mpsc::sync_channel(0);
        let decoder = scope.spawn(move || decode_frames(receive, shared));
        let result = poll_frames(io, shared, send);
        decoder.join().map_err(|_| anyhow::anyhow!("Display decoder stopped"))??;
        result
    })
}

struct PendingFrame {
    target: Option<String>,
    frame: Frame,
    jpeg: Vec<u8>,
}

fn poll_frames(
    io: &mut (impl Read + Write),
    shared: &Shared,
    send: std::sync::mpsc::SyncSender<PendingFrame>,
) -> Result<()> {
    let mut idle = 0u8;
    let mut next_frame = Instant::now();
    let mut last_target = None;
    loop {
        let mut view = shared.view.lock().unwrap();
        while !view.closed && view.input.is_empty() && view.target == last_target {
            let wait = next_frame.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                break;
            }
            view = shared.pending.wait_timeout(view, wait).unwrap().0;
        }
        if view.closed {
            drop(view);
            write_json(io, &json!({"close": true}))?;
            io.flush()?;
            return Ok(());
        }
        let target = view.target.clone();
        let capture = Instant::now() >= next_frame || target != last_target;
        if capture {
            let interval = if idle >= 12 && view.input.is_empty() && target == last_target {
                Duration::from_millis(50)
            } else {
                Duration::from_secs(1) / 60
            };
            // Keep a steady cadence through timer jitter. Never queue catch-up frames.
            let now = Instant::now();
            next_frame = if target != last_target || now >= next_frame + interval {
                now + interval
            } else {
                next_frame + interval
            };
            last_target = target.clone();
        }
        let count = view.input.len().min(64);
        let input: Vec<_> = view.input.drain(..count).collect();
        drop(view);
        write_json(
            io,
            &json!({
                "screen": target, "quality": "balanced", "input_only": !capture, "input": input
            }),
        )?;
        io.flush()?;
        let frame: Frame = read_json(io)?;
        let jpeg = read_frame_image(io, frame.jpeg)?;
        if count > 0 && !capture {
            next_frame = Instant::now();
        }
        if count > 0 || !frame.unchanged {
            idle = 0;
        } else if capture {
            idle = idle.saturating_add(1);
        }
        if send.send(PendingFrame { target, frame, jpeg }).is_err() {
            return Ok(());
        }
    }
}

fn decode_frames(
    receive: std::sync::mpsc::Receiver<PendingFrame>,
    shared: &Shared,
) -> Result<()> {
    let decoder = window::Decoder::new()?;
    for PendingFrame { target, frame, jpeg } in receive {
        let image = (!jpeg.is_empty())
            .then(|| decoder.decode(&jpeg).map(Arc::new))
            .transpose()?;
        let mut view = shared.view.lock().unwrap();
        if view.target != target {
            continue;
        }
        view.displays = frame.monitors;
        let lost_frame = !frame.unchanged && image.is_none();
        let resized = matches!((&view.frame, &image), (Some(old), Some(new))
            if (old.width, old.height) != (new.width, new.height));
        if view.selected != frame.selected || resized || lost_frame || frame.input_unavailable {
            if view.ready {
                view.release();
            }
            view.ready = false;
        }
        view.selected = frame.selected;
        if !frame.unchanged {
            view.frame = image;
        }
        view.status = if frame.input_unavailable {
            "The other PC is blocking input."
        } else if view.frame.is_none() {
            "Waiting for the other PC’s display…"
        } else {
            ""
        }
        .into();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_ordered_frames_and_input_until_close() -> Result<()> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut client = TcpStream::connect(listener.local_addr()?)?;
        let (mut host, _) = listener.accept()?;
        for socket in [&client, &host] {
            socket.set_nodelay(true)?;
            socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        }
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, 76)
            .encode(&[0; 24], 4, 2, jpeg_encoder::ColorType::Rgb)?;
        let shared = Shared::default();
        thread::scope(|scope| -> Result<()> {
            let viewer = scope.spawn(|| stream(&mut client, &shared));
            let started = Instant::now();
            let mut captures = 0;
            let mut released = false;
            loop {
                let request: serde_json::Value = read_json(&mut host)?;
                if request["close"] == true {
                    break;
                }
                let capture = request["input_only"] == false;
                if capture {
                    captures += 1;
                }
                if !request["input"].as_array().unwrap().is_empty() {
                    assert_eq!(request["input"][0]["type"], "release");
                    released = true;
                }
                if captures == 1 && capture {
                    shared.release();
                }
                if captures == 61 {
                    shared.view.lock().unwrap().closed = true;
                }
                write_json(&mut host, &json!({
                    "monitors": [], "selected": "test", "unchanged": !capture,
                    "jpeg": if capture { jpeg.len() } else { 0 }
                }))?;
                if capture {
                    host.write_all(&jpeg)?;
                }
            }
            viewer.join().unwrap()?;
            assert!(released);
            assert_eq!(captures, 61);
            assert!(shared.view.lock().unwrap().frame.is_some());
            eprintln!("Synthetic loopback: {:.1} FPS", 60.0 / started.elapsed().as_secs_f64());
            Ok(())
        })
    }
}
