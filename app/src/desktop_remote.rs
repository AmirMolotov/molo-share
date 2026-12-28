use anyhow::{Context, Result, anyhow, ensure};
use rcgen::CertifiedKey;
use rune::{Pixels, Waker};
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;

#[path = "desktop_remote_display.rs"]
mod display;
pub mod viewer;

const PORT: u16 = 48733;
const PAIRING_PREFIX: &str = "MOLODESK:";
const WAITING: u8 = 0;
const CONNECTED: u8 = 1;
const ENDED: u8 = 2;
const MAX_MESSAGE: usize = 64 * 1024;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const STREAM_TIMEOUT: Duration = Duration::from_secs(12);
const RECONNECT_WINDOW: Duration = Duration::from_secs(20);

struct Control {
    phase: AtomicU8,
    socket: Mutex<Option<TcpStream>>,
    started: Instant,
    started_unix: u64,
    events: Mutex<VecDeque<String>>,
    device_name: Mutex<Option<String>>,
}

impl Control {
    fn record(&self, event: impl AsRef<str>) {
        let mut events = self.events.lock().unwrap();
        if events.len() == 32 {
            events.remove(1);
        }
        events.push_back(format!(
            "+{} ms · {}",
            self.started.elapsed().as_millis(),
            event.as_ref()
        ));
    }

    fn record_failure(&self, phase: &str, error: &anyhow::Error) {
        // Avoid recording the peer's addresses, credentials or message contents.
        match error.downcast_ref::<io::Error>() {
            Some(error) => self.record(format!(
                "{phase}: {:?} (Windows error {:?})",
                error.kind(),
                error.raw_os_error()
            )),
            None => self.record(format!("{phase}: invalid protocol message or host error")),
        }
    }
}

pub struct RemoteSession {
    pub qr: Pixels,
    pub code: String,
    control: Arc<Control>,
}

impl RemoteSession {
    pub fn browser_handler(session: Option<&Self>) -> molo_share_core::server::BrowserRemoteHandler {
        use molo_share_core::server::BrowserRemoteAccess;

        let host = session.map(|session| (Arc::downgrade(&session.control), session.code.clone()));
        Arc::new(move |access, code, channel| {
            let loopback = match access {
                BrowserRemoteAccess::Local => false,
                BrowserRemoteAccess::Https(browser) => {
                    ensure!(host.as_ref().is_some_and(|(control, expected)| {
                        bool::from(code.as_bytes().ct_eq(expected.as_bytes()))
                            && control.upgrade().is_some_and(|control|
                                control.phase.load(Ordering::Acquire) == WAITING)
                    }), "Get a current Remote Control link from this PC.");
                    ensure!(std::net::UdpSocket::bind((browser, 0)).is_err(), "Open the link on another device.");
                    true
                }
            };
            viewer::serve_browser(code, loopback, channel)
        })
    }

    pub fn start(host: Ipv4Addr, waker: Waker) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))
            .context("Could not start Remote Control on port 48733")?;
        listener.set_nonblocking(true)?;
        let token = random_token()?;
        let resume_token = random_token()?;
        let CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec![host.to_string()])?;
        let pin = hex(&Sha256::digest(cert.der().as_ref()));
        let config = ServerConfig::builder_with_provider(tls_provider().into())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
            )?;
        let code = format!(
            "{PAIRING_PREFIX}{}",
            json!({"host": host.to_string(), "port": PORT, "pin": pin, "token": token})
        );
        let qr = crate::playback::qr_pixels(&code)?;
        let preferred = display::active_monitor();
        let control = Arc::new(Control {
            phase: AtomicU8::new(WAITING),
            socket: Mutex::new(None),
            started: Instant::now(),
            started_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            events: Mutex::new(VecDeque::new()),
            device_name: Mutex::new(None),
        });
        control.record("Remote pairing QR displayed");
        let worker_control = control.clone();
        thread::Builder::new()
            .name("molo-remote".into())
            .spawn(move || {
                display::prepare_thread();
                listen(
                    listener,
                    Arc::new(config),
                    &token,
                    &resume_token,
                    preferred.as_deref(),
                    &worker_control,
                    &waker,
                );
                worker_control.record("Remote Control listener ended");
                worker_control.phase.store(ENDED, Ordering::Release);
                waker();
            })?;
        Ok(Self { qr, code, control })
    }

    pub fn connected(&self) -> bool {
        self.control.phase.load(Ordering::Acquire) == CONNECTED
    }

    pub fn ended(&self) -> bool {
        self.control.phase.load(Ordering::Acquire) == ENDED
    }

    pub fn device_name(&self) -> String {
        self.control
            .device_name
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "Remote device".into())
    }

    pub fn diagnostics(&self) -> String {
        let mut report = format!(
            "Molo Share · Remote Control (Windows)\nStarted at Unix time {}\n",
            self.control.started_unix
        );
        for event in self.control.events.lock().unwrap().iter() {
            report.push_str(event);
            report.push('\n');
        }
        report
    }
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        self.control.phase.store(ENDED, Ordering::Release);
        if let Some(socket) = self.control.socket.lock().unwrap().take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[expect(deprecated, reason = "Molo Share builds rustls with the ring provider")]
fn tls_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn random_token() -> Result<String> {
    let mut secret = [0; 24];
    getrandom::fill(&mut secret)
        .map_err(|error| anyhow!("Could not create a pairing secret: {error}"))?;
    Ok(hex(&secret))
}

fn listen(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    token: &str,
    resume_token: &str,
    preferred: Option<&str>,
    control: &Control,
    waker: &Waker,
) {
    let mut expires = Instant::now() + Duration::from_secs(180);
    while Instant::now() < expires {
        let phase = control.phase.load(Ordering::Acquire);
        if phase == ENDED {
            break;
        }
        let (socket, peer) = match listener.accept() {
            Ok(pair) => pair,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(80));
                continue;
            }
            Err(_) => break,
        };
        if !matches!(peer.ip(), IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() || ip.is_loopback())
        {
            continue;
        }
        if socket.set_nonblocking(false).is_err()
            || socket.set_read_timeout(Some(HANDSHAKE_TIMEOUT)).is_err()
            || socket.set_write_timeout(Some(HANDSHAKE_TIMEOUT)).is_err()
            || socket.set_nodelay(true).is_err()
        {
            continue;
        }
        let Ok(shutdown) = socket.try_clone() else {
            continue;
        };
        {
            let mut slot = control.socket.lock().unwrap();
            if control.phase.load(Ordering::Acquire) == ENDED {
                break;
            }
            *slot = Some(shutdown);
        }
        let Ok(tls) = ServerConnection::new(config.clone()) else {
            break;
        };
        let mut io = StreamOwned::new(tls, socket);
        control.record("Incoming local TCP connection");
        let expected = if phase == WAITING {
            token
        } else {
            resume_token
        };
        let hello = match read_json::<Hello>(&mut io) {
            Ok(hello)
                if hello.version == 1
                    && bool::from(hello.token.as_bytes().ct_eq(expected.as_bytes())) =>
            {
                Some(hello)
            }
            Ok(_) => {
                control.record("Pairing credentials or protocol version rejected");
                None
            }
            Err(error) => {
                control.record_failure("TLS or pairing request failed", &error);
                None
            }
        };
        if let Some(hello) = hello
            && Instant::now() < expires
            && control
                .phase
                .compare_exchange(phase, CONNECTED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            if phase == WAITING {
                *control.device_name.lock().unwrap() = hello
                    .device
                    .as_deref()
                    .and_then(molo_share_core::server::device_label);
            }
            control.record(if phase == WAITING {
                "Remote pairing accepted"
            } else {
                "Controller resumed the session"
            });
            waker();
            let _ = io.sock.set_read_timeout(Some(STREAM_TIMEOUT));
            let _ = io.sock.set_write_timeout(Some(STREAM_TIMEOUT));
            let outcome = session(&mut io, control, preferred, resume_token);
            match outcome {
                Err(error) if error.downcast_ref::<io::Error>().is_some() => {
                    control.record_failure(
                        "Display stream interrupted; waiting for the controller to reconnect",
                        &error,
                    );
                    expires = Instant::now() + RECONNECT_WINDOW;
                }
                Err(error) => {
                    control.record_failure("Display stream ended", &error);
                    break;
                }
                Ok(()) => break,
            }
        }
        control.socket.lock().unwrap().take();
    }
}

#[derive(Deserialize)]
struct Hello {
    version: u8,
    token: String,
    device: Option<String>,
}

#[derive(Deserialize)]
struct Request {
    screen: Option<String>,
    quality: Option<display::Quality>,
    #[serde(default)]
    input: Vec<display::Command>,
    #[serde(default)]
    input_only: bool,
    #[serde(default)]
    close: bool,
}

fn read_json<T: DeserializeOwned>(io: &mut impl Read) -> Result<T> {
    let mut length = [0; 4];
    io.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    ensure!(
        (1..=MAX_MESSAGE).contains(&length),
        "Invalid remote request size"
    );
    let mut bytes = vec![0; length];
    io.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn write_json(io: &mut impl Write, value: &impl Serialize) -> Result<()> {
    // Send the length and JSON in one TLS write.
    let mut message = vec![0; 4];
    serde_json::to_writer(&mut message, value)?;
    let length = message.len() - 4;
    ensure!(length <= MAX_MESSAGE, "Remote message is too large");
    message[..4].copy_from_slice(&(length as u32).to_be_bytes());
    io.write_all(&message)?;
    Ok(())
}

fn session(
    io: &mut (impl Read + Write),
    control: &Control,
    preferred: Option<&str>,
    resume_token: &str,
) -> Result<()> {
    write_json(
        io,
        &json!({"ok": true, "resume": resume_token, "frameModes": true, "nativeKeys": true}),
    )?;
    io.flush()?;
    let mut input = display::RemoteInput::default();
    let mut prior = None;
    let mut last_quality = None;
    let mut capture = display::Frames::default();
    let mut frames = 0u64;
    while control.phase.load(Ordering::Acquire) == CONNECTED {
        let request: Request = read_json(io)?;
        if request.close {
            control.record(format!(
                "Controller requested disconnect after {frames} display frames"
            ));
            return Ok(());
        }
        ensure!(request.input.len() <= 64, "Too many pending input events");
        let displays = display::monitors();
        let desired = request.screen.as_deref().or(preferred);
        let Some(screen) = displays
            .iter()
            .find(|monitor| Some(monitor.id.as_str()) == desired)
            .or_else(|| displays.first())
        else {
            input.release();
            prior = None;
            capture.invalidate();
            write_json(
                io,
                &json!({"monitors": [], "selected": "", "jpeg": 0, "inputUnavailable": false}),
            )?;
            io.flush()?;
            continue;
        };
        let geometry = (
            screen.id.clone(),
            screen.bounds.left,
            screen.bounds.top,
            screen.width,
            screen.height,
        );
        let mut input_unavailable = false;
        let same_display = prior.as_ref() == Some(&geometry);
        if !same_display {
            input.release();
        } else {
            for command in request.input {
                if control.phase.load(Ordering::Acquire) != CONNECTED {
                    return Ok(());
                }
                input_unavailable |= !input.apply(command, screen.bounds);
            }
        }
        if input_unavailable {
            input.release();
        }
        let quality = request.quality.unwrap_or(display::Quality::Legacy);
        if !same_display || last_quality != Some(quality) || input_unavailable {
            capture.invalidate();
        }
        let result = if request.input_only
            && same_display
            && last_quality == Some(quality)
            && !input_unavailable
        {
            Ok(None)
        } else {
            capture.capture(screen.bounds, quality, request.quality.is_some())
        };
        let (jpeg, unchanged) = match result {
            Ok(Some(bytes)) => (bytes, false),
            Ok(None) => (Vec::new(), true),
            Err(_) => (Vec::new(), false),
        };
        let available = unchanged || !jpeg.is_empty();
        if !available {
            input.release();
            capture.invalidate();
        }
        write_json(
            io,
            &json!({
                "monitors": displays, "selected": screen.id, "jpeg": jpeg.len(),
                "inputUnavailable": input_unavailable, "unchanged": unchanged
            }),
        )?;
        io.write_all(&jpeg)?;
        io.flush()?;
        frames += 1;
        if frames == 1 {
            control.record(format!(
                "First display sent ({} displays, {} JPEG bytes)",
                displays.len(),
                jpeg.len()
            ));
        }
        prior = available.then_some(geometry);
        last_quality = Some(quality);
        if input_unavailable {
            capture.invalidate();
        }
    }
    Ok(())
}
