use crate::{
    Page, peer,
    playback::{self, Playback},
    ui::*,
};
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue},
    sys::{jint, jstring},
};
use molo_share_core::{
    Entry, Transfer, local_link,
    optical::{Frame, Receiver, decode_setup},
};
use rune::{El, Pixels, Tx, Waker, col, row};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs::OpenOptions,
    sync::{Arc, Mutex},
};
use url::Url;

struct Host {
    vm: JavaVM,
    activity: GlobalRef,
}

static HOST: Mutex<Option<Host>> = Mutex::new(None);
static EVENTS: Mutex<VecDeque<(String, String)>> = Mutex::new(VecDeque::new());
static THUMBNAILS: Mutex<Vec<(String, Pixels)>> = Mutex::new(Vec::new());
static WAKER: Mutex<Option<Waker>> = Mutex::new(None);
static OPTICAL: Mutex<Option<Arc<Mutex<Receiver>>>> = Mutex::new(None);

pub struct State {
    pub page: Page,
    pub notice: Option<(String, bool)>,
    pub dark_mode: bool,
    pub gallery_letter: Option<usize>,
    pub gallery_letter_until: Option<std::time::Instant>,
    base: Option<Url>,
    pending_base: Option<Url>,
    relative: String,
    request: u64,
    loading: bool,
    entries: Vec<Entry>,
    received: Option<(String, u64)>,
    playback: Option<Playback>,
    preparing: bool,
    frame_bytes: u64,
    starting_host: bool,
    hosting: bool,
    wifi: Option<(String, Pixels, Option<String>)>,
    connected_devices: Vec<String>,
    bluetooth_waiting: bool,
    inbox: Option<Vec<Entry>>,
    thumbnails: HashMap<String, Option<Pixels>>,
    listing_generation: u64,
    received_generation: u64,

    library_revision: Option<u64>,
    library_name: Option<String>,
    party_files: Vec<String>,
    direct_notice: Option<(String, String)>,
    directory_stamp: Option<String>,
    next_watch: f64,
    next_activity: f64,
    downloads: Vec<Download>,
    receiving: Vec<Transfer>,
    network_activity: Vec<Transfer>,
    recent: Option<Recent>,
}

#[derive(serde::Deserialize)]
struct Download {
    id: String,
    name: String,
    bytes: u64,
}

enum Recent {
    Download,
    Inbox(String, u64),
    Optical,
}

impl State {
    pub fn new() -> Self {
        Self {
            page: Page::Connect,
            notice: None,
            dark_mode: false,
            gallery_letter: None,
            gallery_letter_until: None,
            base: None,
            pending_base: None,
            relative: String::new(),
            request: 0,
            loading: false,
            entries: Vec::new(),
            received: None,
            playback: None,
            preparing: false,
            frame_bytes: playback::DEFAULT_FRAME_BYTES,
            starting_host: false,
            hosting: false,
            wifi: None,
            connected_devices: Vec::new(),
            bluetooth_waiting: false,
            inbox: None,
            thumbnails: HashMap::new(),
            listing_generation: 0,
            received_generation: 0,

            library_revision: None,
            library_name: None,
            party_files: Vec::new(),
            direct_notice: None,
            directory_stamp: None,
            next_watch: 0.0,
            next_activity: 0.0,
            downloads: Vec::new(),
            receiving: Vec::new(),
            network_activity: Vec::new(),
            recent: None,
        }
    }

    fn command(&mut self, kind: &str, data: Value) {
        if dispatch(kind, &data.to_string()).is_err() {
            self.notice = Some((
                "Android could not open this action. Try again.".into(),
                true,
            ));
            self.loading = false;
            if kind == "wifi_on" {
                self.starting_host = false;
            }
        }
    }

    fn pair(&mut self, value: &str) {
        if self.hosting || self.starting_host {
            self.problem("End your host session before joining another device.");
            return;
        }
        let Some(mut base) = local_link(value.trim()) else {
            self.notice = Some((
                "Scan the pairing QR shown on the other device.".into(),
                true,
            ));
            return;
        };
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        self.pending_base = Some(base);
        self.load(String::new());
    }

    fn load(&mut self, path: String) {
        self.request_listing(path, false);
    }

    fn request_listing(&mut self, path: String, quiet: bool) {
        self.gallery_letter = None;
        let Some(base) = self.pending_base.as_ref().or(self.base.as_ref()) else {
            return;
        };
        let mut url = base.join("files").expect("validated local share address");
        url.query_pairs_mut().append_pair("path", &path);
        if self.pending_base.is_none() && let Some(revision) = self.library_revision {
            url.query_pairs_mut().append_pair("revision", &revision.to_string());
        }
        self.request += 1;
        self.loading = true;
        if !quiet {
            self.notice = None;
        }
        self.command(
            "list",
            json!({"url": url.as_str(), "path": path, "id": self.request, "quiet": quiet}),
        );
    }

    fn file_url(&self, path: &str, download: bool) -> Option<Url> {
        let base = self.base.as_ref()?;
        let mut url = base.join("file").expect("validated local share address");
        url.query_pairs_mut()
            .append_pair("path", path)
            .append_pair("download", if download { "true" } else { "false" });
        if let Some(revision) = self.library_revision {
            url.query_pairs_mut()
                .append_pair("revision", &revision.to_string());
        }
        Some(url)
    }

    fn open_file(&mut self, entry: &Entry, preview: bool, open_after_save: bool) {
        let Some(url) = self.file_url(&entry.path, !preview) else {
            return;
        };
        let mut data = json!({"url": url.as_str(), "name": entry.name, "image": !entry.video,
            "bytes": entry.bytes, "openAfterSave": open_after_save});
        if preview && !entry.video {
            let photos: Vec<_> = gallery_entries(&self.entries)
                .into_iter()
                .filter(|item| !item.directory && item.image && !item.video)
                .filter_map(|item| {
                    let url = self.file_url(&item.path, false)?;
                    Some(json!({"name": item.name, "url": url.as_str()}))
                })
                .collect();
            data["photos"] = json!(photos);
        }
        self.command(if preview { "play" } else { "download" }, data);
    }

    fn save_folder(&mut self, path: &str, name: &str) {
        if let Some(url) = self.file_url(path, true) {
            self.command("download", json!({"url": url.as_str(), "name": format!("{name}.zip")}));
        }
    }

    fn request_thumbnail(&mut self, key: &str, entry: &Entry, source: MediaSource) {
        if self.thumbnails.contains_key(key) {
            return;
        }
        let url = if source == MediaSource::Share {
            let Some(url) = self.file_url(&entry.path, false) else {
                return;
            };
            Some(url.to_string())
        } else {
            None
        };
        let data = json!({
            "key": key, "url": url, "name": entry.name, "video": entry.video,
            "received": source == MediaSource::Received, "bytes": entry.bytes,
        });
        if dispatch("thumbnail", &data.to_string()).is_ok() {
            self.thumbnails.insert(key.into(), None);
        }
    }

    fn request_folder_cover(&mut self, key: &str, path: &str) {
        if self.thumbnails.contains_key(key) {
            return;
        }
        let Some(base) = &self.base else { return };
        let (Ok(mut listing), Ok(mut file)) = (base.join("files"), base.join("file")) else {
            return;
        };
        listing.query_pairs_mut().append_pair("path", path);
        if let Some(revision) = self.library_revision {
            file.query_pairs_mut()
                .append_pair("revision", &revision.to_string());
        }
        let data = json!({"key": key, "folder": listing.as_str(), "file": file.as_str()});
        if dispatch("thumbnail", &data.to_string()).is_ok() {
            self.thumbnails.insert(key.into(), None);
        }
    }

    fn problem(&mut self, error: impl std::fmt::Display) {
        self.notice = Some((error.to_string(), true));
    }

    fn stop_playback(&mut self) {
        self.playback = None;
        peer::stop_playback();
        self.command("clear_optical", json!({}));
    }
}

pub(super) fn gallery_tick() {
    let _ = dispatch("gallery_tick", "{}");
}

fn dispatch(kind: &str, data: &str) -> jni::errors::Result<()> {
    let host = HOST.lock().unwrap();
    let host = host
        .as_ref()
        .ok_or(jni::errors::Error::NullPtr("Android activity"))?;
    let mut env = host.vm.attach_current_thread()?;
    let kind = env.new_string(kind)?;
    let data = env.new_string(data)?;
    env.call_method(
        host.activity.as_obj(),
        "dispatch",
        "(Ljava/lang/String;Ljava/lang/String;)V",
        &[JValue::Object(&kind), JValue::Object(&data)],
    )?;
    Ok(())
}

pub fn setup(_: &mut State, waker: Waker) {
    *WAKER.lock().unwrap() = Some(waker);
}

pub fn poll(state: &mut State, now: f64, tx: &mut Tx) -> bool {
    let events = std::mem::take(&mut *EVENTS.lock().unwrap());
    let mut updated = expire_gallery_letter(state) | !events.is_empty();
    for (event, data) in events {
        match event.as_str() {
            "appearance" => state.dark_mode = data == "dark",
            "pair" => state.pair(&data),
            "received" => {
                if let Ok(received) = serde_json::from_str(&data) {
                    state.received = Some(received);
                    state.recent = Some(Recent::Optical);
                    state.received_generation += 1;
                    state
                        .thumbnails
                        .retain(|key, _| !key.starts_with("received-"));
                    state.page = Page::Offline;
                    state.notice = None;
                }
            }
            "notice" => state.notice = (!data.is_empty()).then_some((data, false)),
            "party_files" => {
                if let Ok(value) = serde_json::from_str::<Value>(&data)
                    && state.pending_base.is_none()
                    && (state.base.as_ref().map(Url::as_str) == value["base"].as_str()
                        || state.hosting && state.base.is_none())
                    && let Ok(files) = serde_json::from_value(value["shared"].clone())
                {
                    state.party_files = files;
                    if let Some(notice) = value["notice"].as_str() {
                        state.notice = Some((notice.to_owned(), false));
                    }
                    if let (Some(id), Some(message)) = (value["directId"].as_str(), value["directMessage"].as_str()) {
                        state.direct_notice = Some((id.into(), message.into()));
                    }
                }
            }
            "error" => state.notice = Some((data, true)),
            "downloads" => {
                if let Ok(downloads) = serde_json::from_str(&data) {
                    state.downloads = downloads;
                    if !state.downloads.is_empty() {
                        state.recent = Some(Recent::Download);
                        state.notice = None;
                    }
                }
            }
            "peer_received" => {
                if let Ok((name, bytes)) = serde_json::from_str(&data) {
                    state.recent = Some(Recent::Inbox(name, bytes));
                }
            }
            "transfer" => {
                if let Ok(transfer) = serde_json::from_str::<Transfer>(&data) {
                    if let Some(current) = state
                        .receiving
                        .iter_mut()
                        .find(|item| item.id == transfer.id)
                    {
                        *current = transfer;
                    } else {
                        state.receiving.insert(0, transfer);
                    }
                }
            }
            "transfer_end" => state.receiving.retain(|item| item.id != data),
            "library" => {
                if let Ok(info) = serde_json::from_str::<Value>(&data)
                    && state.pending_base.is_none()
                    && let Some(base) = &state.base
                    && info["base"].as_str() == Some(base.as_str())
                    && let Some(revision) = info["revision"].as_u64()
                    && state
                        .library_revision
                        .is_none_or(|previous| revision >= previous)
                {
                    state.library_name = info["name"].as_str().map(str::to_owned);
                    let changed_root = state
                        .library_revision
                        .is_some_and(|previous| previous != revision);
                    state.library_revision = Some(revision);
                    if changed_root {
                        state.entries.clear();
                        state.relative.clear();
                        state.directory_stamp = None;
                        state.load(String::new());
                        if state.page == Page::Files {
                            tx.scroll_to_instant("content-scroll", 0.0, 0.0);
                        }
                    } else if !state.loading
                        && info["id"].as_u64() == Some(state.request)
                        && info["path"].as_str() == Some(state.relative.as_str())
                        && let Some(directory) = info["directory"].as_object()
                    {
                        match directory.get("stamp") {
                            Some(Value::String(stamp)) if Some(stamp) != state.directory_stamp.as_ref() => {
                                state.request_listing(state.relative.clone(), true);
                            }
                            Some(Value::Null) if !state.relative.is_empty() => {
                                state.load(String::new());
                            }
                            _ => {}
                        }
                    }
                }
            }
            "wifi_link" => {
                state.starting_host = false;
                state.hosting = true;
                if let Ok(value) = serde_json::from_str::<Value>(&data)
                    && let Some(link) = value["link"].as_str()
                {
                    let canonical = local_link(link);
                    match playback::qr_pixels(canonical.as_ref().map_or(link, Url::as_str)) {
                        Ok(qr) => state.wifi = Some((
                            link.to_owned(),
                            qr,
                            value["password"].as_str().map(str::to_owned),
                        )),
                        Err(error) => state.problem(error),
                    }
                }
            }
            "wifi_error" => {
                state.starting_host = false;
                state.problem(data);
            }
            "wifi_off" => {
                state.hosting = false;
                state.wifi = None;
                state.connected_devices.clear();
                state.direct_notice = None;
            }
            "wifi_unavailable" => {
                state.hosting = true;
                state.wifi = None;
                state.connected_devices.clear();
            }
            "bluetooth_wait" => state.bluetooth_waiting = true,
            "bluetooth_idle" => {
                state.bluetooth_waiting = false;
                state.receiving.retain(|item| item.id != "bluetooth");
            }
            "inbox" => match serde_json::from_str(&data) {
                Ok(entries) => {
                    state.inbox = Some(entries);
                }
                Err(error) => state.problem(error),
            },
            "optical_preparing" => {
                state.playback = None;
                peer::stop_playback();
                state.preparing = true;
                state.page = Page::Offline;
                state.notice = None;
                tx.instant();
                tx.scroll_to_instant("content-scroll", 0.0, 0.0);
            }
            "optical_ready" => {
                state.preparing = false;
                match peer::start_playback() {
                    Ok(playback) => state.playback = Some(playback),
                    Err(error) => state.problem(error),
                }
                tx.instant();
            }
            "optical_error" => {
                state.preparing = false;
                state.problem(data);
            }
            "list" => {
                let Ok(value) = serde_json::from_str::<Value>(&data) else {
                    continue;
                };
                if value["id"].as_u64() != Some(state.request) {
                    continue;
                }
                state.loading = false;
                match serde_json::from_value::<Vec<Entry>>(value["files"].clone()) {
                    Ok(entries) => {
                        let path = value["path"].as_str().unwrap_or("");
                        let changed_directory =
                            state.relative != path || state.pending_base.is_some();
                        if let Some(base) = state.pending_base.take() {
                            state.base = Some(base);
                            state.page = Page::Files;
                            state.library_name = None;
                            state.party_files.clear();
                            state.direct_notice = None;
                            state.next_watch = 0.0;
                        }
                        state.library_revision = value["revision"].as_u64();
                        state.directory_stamp = value["stamp"].as_str().map(str::to_owned);
                        state.entries = entries;

                        state.listing_generation = state.request;
                        state.thumbnails.retain(|key, _| !key.starts_with("share-"));
                        state.relative = path.into();
                        if changed_directory && state.page == Page::Files {
                            tx.scroll_to_instant("content-scroll", 0.0, 0.0);
                        }
                    }
                    Err(_) => {
                        state.pending_base = None;
                        if value["quiet"].as_bool() != Some(true) {
                            state.problem(
                                value["error"]
                                    .as_str()
                                    .unwrap_or("The sharing device returned an unreadable file list."),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for (key, pixels) in std::mem::take(&mut *THUMBNAILS.lock().unwrap()) {
        if let Some(slot) = state.thumbnails.get_mut(&key) {
            *slot = Some(pixels);
            updated = true;
        }
    }
    if now >= state.next_activity {
        state.next_activity = now + 0.4;
        if state.wifi.is_some() {
            let devices = peer::connected_devices();
            if devices != state.connected_devices {
                state.connected_devices = devices;
                updated = true;
            }
        }
        let activity = peer::transfers();
        if activity != state.network_activity {
            if let Some(item) = activity.iter().find(|item| {
                item.complete
                    && !state
                        .network_activity
                        .iter()
                        .any(|old| old.complete && old.id == item.id)
            }) {
                let _ = dispatch("inbox", "{}");
                let _ = dispatch(
                    "notify_received",
                    &json!({"id": item.id, "name": item.name}).to_string(),
                );
                state.recent = Some(Recent::Inbox(item.name.clone(), item.received));
            }
            state.network_activity = activity;
            updated = true;
        }
    }
    tx.wake_at_key(rune::WakeKey::new(4), state.next_activity);
    if let Some(base) = &state.base {
        if now >= state.next_watch {
            state.next_watch = now + 2.5;
            if let Ok(mut url) = base.join("library") {
                let mut watch = json!({"base": base.as_str(), "id": state.request});
                if state.page == Page::Files && !state.loading {
                    url.query_pairs_mut().append_pair("path", &state.relative);
                    watch["path"] = json!(state.relative);
                }
                watch["url"] = json!(url.as_str());
                let _ = dispatch("watch_library", &watch.to_string());
            }
        }
        tx.wake_at_key(rune::WakeKey::new(5), state.next_watch);
    } else if state.hosting && state.wifi.is_some() {
        if now >= state.next_watch {
            state.next_watch = now + 2.5;
            let _ = dispatch("watch_host_workspace", "{}");
        }
        tx.wake_at_key(rune::WakeKey::new(5), state.next_watch);
    }
    if state.page == Page::Offline
        && let Some(playback) = &mut state.playback
    {
        match playback.tick(now, tx) {
            Ok(changed) => updated |= changed,
            Err(error) => {
                state.stop_playback();
                state.problem(error);
                updated = true;
            }
        }
    }
    updated
}

pub fn on_key(state: &mut State, key: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if key.key != rune::Key::Escape {
        return false;
    }
    if matches!(state.page, Page::Transfers | Page::Preferences) {
        open_page(state, tx, Page::Connect);
    } else if state.page == Page::Offline {
        open_page(state, tx, Page::Host);
    } else if state.page == Page::Files && !state.relative.is_empty() {
        parent(state);
    } else {
        return false;
    }
    true
}

pub fn status(state: &State) -> (&'static str, bool) {
    if state.loading {
        ("Connecting…", false)
    } else if state.base.is_some() {
        ("Device connected", true)
    } else if state.wifi.is_some() {
        ("Hosting", true)
    } else if state.hosting {
        ("Waiting for Wi-Fi", false)
    } else {
        ("No device connected", false)
    }
}

pub fn party_name(state: &State) -> Option<String> {
    if state.wifi.is_some() {
        Some("Hosting".into())
    } else {
        state.base.as_ref().map(|_| {
            state.library_name.as_ref().map_or_else(|| "Party connected".into(), |name| format!("Party · {name}"))
        })
    }
}

fn disconnect_party(state: &mut State, tx: &mut Tx) {
    if state.hosting {
        state.command("wifi_off", json!({}));
    } else {
        state.base = None;
        state.pending_base = None;
        state.library_name = None;
        state.party_files.clear();
        state.direct_notice = None;
        state.library_revision = None;
        state.directory_stamp = None;
        state.entries.clear();
        state.relative.clear();
        state.gallery_letter = None;
        state.request += 1;
        state.loading = false;
        state.notice = None;
    }
    if state.page == Page::Files {
        state.page = Page::Connect;
        tx.instant();
        tx.scroll_to_instant("content-scroll", 0.0, 0.0);
    }
}

fn parent(state: &mut State) {
    let path = state
        .relative
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent);
    state.load(path.into());
}

fn scan_qr(state: &mut State, _: &mut Tx) {
    state.command("scan", json!({}));
}

fn scan_network(state: &mut State, _: &mut Tx) {
    state.command("discover", json!({}));
}

fn choose_optical(state: &mut State, _: &mut Tx) {
    state.command("optical_pick", json!({"frameBytes": state.frame_bytes}));
}

pub fn open_page(state: &mut State, tx: &mut Tx, page: Page) {
    let page = if page == Page::Connect && state.base.is_some() {
        Page::Files
    } else {
        page
    };
    if state.page != page {
        state.page = page;
        state.notice = None;
        tx.instant();
        tx.scroll_to_instant("content-scroll", 0.0, 0.0);
    }
}

pub fn content(state: &State, workspace: Workspace) -> El {
    match state.page {
        Page::Connect => connect(state),
        Page::Files => files(state, workspace),
        Page::Host => host(state),
        Page::Offline => offline(state, workspace.compact(), workspace.scale),
        Page::Transfers => transfers(state),
        Page::Preferences => preferences(state)
            .child(button("bluetooth-relay", "Bluetooth relay", "bluetooth", false, |state, _| {
                state.command("bluetooth_relay", json!({}));
            }))
            .child(icon_button("remote-diagnostics", "Copy Remote Control diagnostics", "copy",
                |state, _| state.command("remote_diagnostics", json!({})))),
    }
}

fn connect(state: &State) -> El {
    let mut actions = panel().fill(accent_surface())
        .child(button("scan-qr", "Scan QR", "scan", true, scan_qr));
    if !state.hosting && !state.starting_host {
        actions = actions.child(button(
            "scan-network", "Find nearby host", "wifi", false, scan_network,
        ));
    }
    col().w_full().gap(10.0)
        .child(label("Connect", 26.0, ink()))
        .child(actions)
        .child(button("bluetooth-send", "Send via Bluetooth", "bluetooth", false, |state, _| {
            state.command("bluetooth_send", json!({}));
        }))
}

fn host(state: &State) -> El {
    let mut share = panel().fill(accent_surface());
    if let Some((link, qr, password)) = &state.wifi {
        let copy = link.clone();
        let manual = password.as_deref().and_then(|password| molo_share_core::manual_invite(link, password));
        let address = manual.as_ref().map_or(link.as_str(), Url::as_str);
        share = share
            .child(row().w_full().justify_center().child(playback::qr_view(
                "phone-pairing", qr, 176.0, "Host invite QR code",
            )))
            .child(label("Type in browser", 13.0, ink()))
            .child(label(address.strip_prefix("http://").unwrap_or(address), 12.0, ink()).wrap().wrap_anywhere())
            .child(button("copy-wifi-link", "Copy invite link", "copy", false, move |state, tx| {
                tx.copy(copy.clone());
                state.notice = Some(("Invite link copied.".into(), false));
            }));
        if let Some(manual) = &manual {
            share = share.child(body(format!("Join code · {}", manual.path().trim_start_matches("/j/"))));
        }
        if !state.connected_devices.is_empty() {
            share = share.child(party_graph(&state.connected_devices));
        }
        share = share
            .child(button("wifi-pick", "Add a file", "folder", true, |state, _| {
                state.command("wifi_pick", json!({}));
            }))
            .child(button("open-workspaces", "Workspaces", "wifi", false, open_workspace));
    } else if state.hosting {
        share = share.child(body("Reconnect this phone to Wi-Fi or Ethernet to show the invite."));
    } else if state.starting_host {
        share = share.child(body("Starting host…"));
    } else if state.pending_base.is_some() {
        share = share.child(body("Connecting to a host…"));
    } else if state.base.is_some() {
        share = share.child(body("Disconnect from the current host to start sharing."))
            .child(button("disconnect-guest", "Disconnect", "stop", false, disconnect_party));
    } else {
        share = share
            .child(body("Connect your phone and desktop to the same local network. The desktop can use Ethernet."))
            .child(button("host-wifi", "Start hosting", "wifi", true, |state, _| {
                state.starting_host = true;
                state.command("wifi_on", json!({}));
            }));
    }
    if state.hosting {
        share = share.child(button("stop-wifi", "End hosting", "stop", false, disconnect_party));
    }
    let bluetooth = if state.bluetooth_waiting {
        button("bluetooth-cancel", "Stop Bluetooth receive", "stop", false, |state, _| {
            state.command("bluetooth_cancel", json!({}));
        })
    } else {
        button("bluetooth-receive", "Receive via Bluetooth", "bluetooth", false, |state, _| {
            state.command("bluetooth_receive", json!({}));
        })
    };
    col().w_full().gap(10.0)
        .child(label("Host", 26.0, ink()))
        .child(share)
        .child(bluetooth)
        .child(button("offline", "Send offline", "qr", false, |state, tx| {
            open_page(state, tx, Page::Offline);
        }))
}

pub fn gallery_files(state: &State) -> &[Entry] {
    if state.page == Page::Files && state.base.is_some() {
        &state.entries
    } else {
        &[]
    }
}

pub fn change_appearance(state: &mut State, dark: bool) {
    state.dark_mode = dark;
    state.command("appearance", json!({"dark": dark}));
}

pub fn open_inbox(state: &mut State, tx: &mut Tx) {
    open_page(state, tx, Page::Transfers);
    state.command("inbox", json!({}));
}

pub fn has_activity(state: &State) -> bool {
    state.recent.is_some()
        || !state.receiving.is_empty()
        || state.network_activity.iter().any(|item| !item.complete)
}

pub fn activity(state: &State, compact: bool) -> El {
    let mut card = panel().padding(8.0).gap(4.0).fill(rail()).child(
        row()
            .w_full()
            .center_y()
            .child(label("Activity", 12.0, ink())),
    );
    let active = state
        .receiving
        .iter()
        .chain(state.network_activity.iter())
        .filter(|item| !item.complete);
    for item in active.take(if compact { 1 } else { 3 }) {
        card = card.child(transfer_progress(item));
    }
    if matches!(state.recent, Some(Recent::Download))
        && let Some(download) = state.downloads.first()
    {
        let id = download.id.clone();
        card = card.child(recent_row(
            "latest-download",
            &download.name,
            download.bytes,
            move |state, _| {
                state.command("open_download", json!({"id": id}));
            },
        ));
    } else if let Some(Recent::Inbox(name, bytes)) = &state.recent {
        let open_name = name.clone();
        card = card.child(recent_row(
            "latest-incoming",
            name,
            *bytes,
            move |state, _| {
                state.command("open_inbox_file", json!({"name": open_name}));
            },
        ));
    } else if let Some((name, size)) = &state.received {
        let name = name.clone();
        card = card.child(recent_row("latest-qr", &name, *size, |state, _| {
            state.page = Page::Offline;
        }));
    } else if let Some(entry) = state.inbox.as_ref().and_then(|entries| entries.first()) {
        let name = entry.name.clone();
        card = card.child(recent_row(
            "latest-peer",
            &entry.name,
            entry.bytes,
            move |state, _| {
                state.command("open_inbox_file", json!({"name": name}));
            },
        ));
    } else if state.receiving.is_empty() && state.network_activity.is_empty() {
        card = card.child(label("No incoming files yet", 11.0, muted()));
    }
    card
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaSource {
    Share,
    Received,
}

fn offline(state: &State, compact: bool, scale: f32) -> El {
    let section = col()
        .w_full()
        .gap(8.0)
        .child(label("Offline QR", 26.0, ink()));
    if let Some(playback) = &state.playback {
        return section.child(playback::interface(
            playback,
            compact,
            scale,
            choose_optical,
            |state, _| {
                if let Some(playback) = &mut state.playback {
                    playback.toggle_pause();
                }
            },
            |state, _| state.stop_playback(),
            |state, fps| {
                if let Some(playback) = &mut state.playback {
                    playback.set_speed(fps);
                }
            },
        ));
    }
    let mut section = section;
    if let Some((name, size)) = &state.received {
        let actions = button(
            "save-received",
            "Save file",
            "download",
            true,
            |state, _| {
                if let Some((name, _)) = &state.received {
                    state.command("save_received", json!({"name": name}));
                }
            },
        );
        let received = Entry {
            name: name.clone(),
            path: name.clone(),
            bytes: *size,
            directory: false,
            video: video_name(name),
            image: molo_share_core::is_image(name),
        };
        let mut card = panel()
            .child(label("Ready to save", 22.0, ink()))
            .child(body(name))
            .child(body(data_amount(*size)));
        if received.previewable() {
            card = card.child(thumbnail(state, &received, MediaSource::Received));
        }
        section = section.child(card.child(actions));
    }
    let sender = if state.preparing {
        panel()
            .padding(12.0)
            .child(label("Preparing file…", 17.0, ink()))
    } else {
        panel()
            .padding(12.0)
            .fill(accent_surface())
            .gap(8.0)
            .child(button("choose-optical", "Send a file", "folder", true, choose_optical))
            .child(playback::frame_size_controls(
                state.frame_bytes,
                |state, bytes| state.frame_bytes = bytes,
            ))
    };
    section.child(sender)
}

fn video_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "mp4" | "webm" | "mkv" | "avi" | "mov" | "3gp" | "m4v" | "ts" | "mpeg" | "mpg"
        )
    })
}

fn transfers(state: &State) -> El {
    let inbox = state.inbox.as_deref().unwrap_or_default();
    let count = state.downloads.len() + inbox.len();
    let downloaded = state.downloads.iter().map(|download| {
        let id = download.id.clone();
        recent_row(
            format!("saved-{id}"),
            &download.name,
            download.bytes,
            move |state, _| {
                state.command("open_download", json!({"id": id}));
            },
        )
    });
    let received = inbox.iter().map(|entry| {
        let name = entry.name.clone();
        let save = name.clone();
        row()
            .w_full()
            .gap(4.0)
            .center_y()
            .child(
                recent_row(
                    format!("received-{}", entry.path),
                    &entry.name,
                    entry.bytes,
                    move |state, _| {
                        state.command("open_inbox_file", json!({"name": name}));
                    },
                )
                .w(0.0)
                .grow(1.0),
            )
            .child(icon_button(
                format!("save-{}", entry.path),
                format!("Save {}", entry.name),
                "download",
                move |state, _| {
                    state.command("save_inbox", json!({"name": save}));
                },
            ))
    });
    let mut list = panel().padding(8.0).gap(4.0);
    for item in downloaded.chain(received) {
        list = list.child(item);
    }
    if count == 0 {
        list = list.child(body("Your downloads and received files appear here."));
    }
    col().w_full().gap(9.0)
        .child(label("Inbox", 26.0, ink()))
        .child(list)
}

fn open_workspace(state: &mut State, _: &mut Tx) {
    if let Some(base) = &state.base {
        let mut url = base.clone();
        url.set_query(Some("workspace=1"));
        state.command("workspace", json!({"url": url.as_str()}));
    } else {
        state.command("workspace", json!({}));
    }
}

pub fn direct_notice_text(state: &State) -> Option<String> {
    state.direct_notice.as_ref().map(|(_, message)| message.clone())
}

pub fn dismiss_direct_notice(state: &mut State, _: &mut Tx) {
    state.direct_notice = None;
}

pub fn open_direct_notice(state: &mut State, _: &mut Tx) {
    let Some((id, _)) = state.direct_notice.take() else {
        return;
    };
    let data = if let Some(base) = &state.base {
        json!({"url": base.as_str(), "directFile": id})
    } else {
        json!({"directFile": id})
    };
    state.command("workspace", data);
}

fn files(state: &State, workspace: Workspace) -> El {
    let shell = col().w_full().gap(8.0);
    if state.base.is_none() {
        return shell
            .child(heading(
                "Shared files",
                "Browse a nearby PC or Android phone.",
            ))
            .child(
                panel()
                    .fill(accent_surface())
                    .child(icon_badge("scan"))
                    .child(label("Join a sharing party", 22.0, ink()).wrap())
                    .child(body("Open Connect to scan a QR or find a party on your Wi-Fi."))
                    .child(button(
                        "connect-to-party",
                        "Open Connect",
                        "scan",
                        true,
                        |state, tx| {
                            state.page = Page::Connect;
                            tx.scroll_to_instant("content-scroll", 0.0, 0.0);
                        },
                    )),
            );
    }
    let title = state
        .relative
        .rsplit('/')
        .next()
        .filter(|part| !part.is_empty())
        .or(state.library_name.as_deref())
        .unwrap_or("Shared files");
    let mut tools = row().w_full().center_y().gap(5.0);
    if !state.relative.is_empty() {
        tools = tools.child(icon_button("up", "Up a folder", "back", |state, _| {
            parent(state)
        }));
    }
    let count = state.entries.len();
    let folder_name = title.to_owned();
    let folder_path = state.relative.clone();
    let tools = tools
        .child(
            col()
                .w(0.0)
                .min_w(0.0)
                .grow(1.0)
                .gap(2.0)
                .child(label(title, 23.0, ink()).truncate())
                .child(label(
                    format!("{count} {}", if count == 1 { "item" } else { "items" }),
                    11.0,
                    muted(),
                )),
        )
        .child(icon_button(
            "download-folder",
            "Download current folder as ZIP",
            "download",
            move |state, _| state.save_folder(&folder_path, &folder_name),
        ))
        .child(icon_button(
            "refresh",
            "Refresh files",
            "refresh",
            |state, _| state.load(state.relative.clone()),
        ));
    let shell = shell.child(
        panel()
            .padding(8.0)
            .fill(accent_surface())
            .child(tools)
            .child(row().w_full().gap(6.0).flex_wrap()
            .child(button("files-workspaces", "Shared and direct files", "wifi", true, open_workspace))
            .child(button("send-file", "Share a file", "upload", false, |state, _| {
                if let Some(base) = &state.base {
                    state.command("workspace", json!({"url": base.as_str(), "pick": true}));
                }
            }))
            .child(button("disconnect-files", "Disconnect", "stop", false, disconnect_party))),
    );
    let shell = if state.party_files.is_empty() {
        shell
    } else {
        let mut recent = panel().child(label("Recently shared with the party", 16.0, ink()));
        for name in &state.party_files {
            recent = recent.child(body(name).truncate());
        }
        shell.child(recent)
    };
    if state.entries.is_empty() {
        return shell.child(panel().child(body(if state.loading {
            "Loading files…"
        } else {
            "This folder is empty."
        })));
    }
    let entries = gallery_entries(&state.entries).into_iter().map(|entry| {
        if entry.directory {
            let key = format!("share-{}-folder-{}", state.listing_generation, entry.path);
            let pixels = state.thumbnails.get(&key).and_then(Option::as_ref);
            let path = entry.path.clone();
            let cover_path = path.clone();
            let cover = folder_cover(pixels).key(key.clone()).on_visible(
                move |state: &mut State, visible, _| {
                    if visible {
                        state.request_folder_cover(&key, &cover_path);
                    }
                },
            );
            let cover = cover
                .label(format!("Open folder {}", entry.name))
                .press_scale(0.98)
                .press_scale_snap_reduced_motion(true)
                .on_press(move |state: &mut State| state.load(path.clone()));
            let folder = entry.clone();
            let download = icon_button(
                format!("download-{}", entry.path),
                format!("Download folder {} as ZIP", entry.name),
                "download",
                move |state, _| state.save_folder(&folder.path, &folder.name),
            );
            media_tile(entry, cover, download)
        } else {
            file_tile(state, entry)
        }
    });
    shell.child(file_grid(entries, workspace.columns()))
}

fn file_tile(state: &State, entry: &Entry) -> El {
    let file = entry.clone();
    let download = icon_button(
        format!("download-{}", entry.path),
        format!("Download {}", entry.name),
        "download",
        move |state, _| state.open_file(&file, false, false),
    );
    if !entry.previewable() {
        let file = entry.clone();
        return entry_tile_with_action(entry, Some(download))
            .label(format!("Save and open {}", entry.name))
            .on_press(move |state: &mut State| state.open_file(&file, false, true));
    }
    media_tile(entry, thumbnail(state, entry, MediaSource::Share), download)
}

fn thumbnail(state: &State, entry: &Entry, source: MediaSource) -> El {
    let prefix = match source {
        MediaSource::Share => format!("share-{}", state.listing_generation),
        MediaSource::Received => format!("received-{}", state.received_generation),
    };
    let key = format!("{prefix}-{}", entry.path);
    let pixels = state.thumbnails.get(&key).and_then(Option::as_ref);
    let media = entry.clone();
    let request = entry.clone();
    media_cover(pixels, entry.video)
        .key(key.clone())
        .label(format!(
            "{} {}",
            if entry.video { "Play" } else { "View" },
            entry.name
        ))
        .on_visible(move |state: &mut State, visible, _| {
            if visible {
                state.request_thumbnail(&key, &request, source);
            }
        })
        .press_scale(0.98)
        .press_scale_snap_reduced_motion(true)
        .on_press(move |state: &mut State| match source {
            MediaSource::Share => state.open_file(&media, true, false),
            MediaSource::Received => state.command("preview_received", json!({"name": media.name})),
        })
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_moloshare_MainActivity_nativeAttach(env: JNIEnv, activity: JObject) {
    if let (Ok(vm), Ok(reference)) = (env.get_java_vm(), env.new_global_ref(&activity)) {
        *HOST.lock().unwrap() = Some(Host {
            vm,
            activity: reference,
        });
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_moloshare_MainActivity_nativeDetach(env: JNIEnv, activity: JObject) {
    let mut host = HOST.lock().unwrap();
    if host.as_ref().is_some_and(|host| {
        env.is_same_object(&activity, host.activity.as_obj())
            .unwrap_or(false)
    }) {
        *host = None;
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_moloshare_MainActivity_nativeEvent(
    mut env: JNIEnv,
    _: JObject,
    kind: JString,
    data: JString,
) {
    if let (Ok(kind), Ok(data)) = (env.get_string(&kind), env.get_string(&data)) {
        EVENTS.lock().unwrap().push_back((kind.into(), data.into()));
        if let Some(waker) = WAKER.lock().unwrap().as_ref() {
            waker();
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_moloshare_MainActivity_nativeThumbnail(
    mut env: JNIEnv,
    _: JObject,
    key: JString,
    width: jint,
    height: jint,
    rgba: JByteArray,
) {
    if !(1..=192).contains(&width) || !(1..=192).contains(&height) {
        return;
    }
    if let (Ok(key), Ok(rgba)) = (env.get_string(&key), env.convert_byte_array(rgba))
        && rgba.len() == (width * height * 4) as usize
    {
        THUMBNAILS.lock().unwrap().push((
            key.into(),
            Pixels::from_rgba(width as u32, height as u32, rgba),
        ));
        if let Some(waker) = WAKER.lock().unwrap().as_ref() {
            waker();
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_moloshare_ScanActivity_nativeOptical(
    mut env: JNIEnv,
    _: JClass,
    operation: JString,
    data: JString,
) -> jstring {
    let reply = (|| -> anyhow::Result<Value> {
        let operation: String = env.get_string(&operation)?.into();
        let data: String = env.get_string(&data)?.into();
        if operation == "inspect" {
            let manifest = if data.starts_with(molo_share_core::optical::START_PREFIX) {
                decode_setup(&data)?
            } else {
                match Frame::decode(&data)? {
                    Frame::Manifest(manifest) => manifest,
                    Frame::Chunk { .. } => return Ok(json!({})),
                }
            };
            manifest.validate()?;
            return Ok(json!({"name": manifest.name}));
        }
        if operation == "reset" {
            let paths: Value = serde_json::from_str(&data)?;
            let open = |key: &str| -> anyhow::Result<_> {
                let path = paths[key]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing transfer storage path"))?;
                Ok(OpenOptions::new()
                    .read(true)
                    .write(true)
                    .truncate(true)
                    .open(path)?)
            };
            let receiver = Receiver::new(open("output")?, open("bitmap")?);
            *OPTICAL.lock().unwrap() = Some(Arc::new(Mutex::new(receiver)));
            return Ok(json!({"active": true}));
        }
        if operation == "close" {
            *OPTICAL.lock().unwrap() = None;
            return Ok(json!({}));
        }
        if operation == "active" {
            return Ok(json!({"active": OPTICAL.lock().unwrap().is_some()}));
        }
        let Some(session) = OPTICAL.lock().unwrap().clone() else {
            return Ok(json!({}));
        };
        let mut receiver = session.lock().unwrap();
        let mut setup = None;
        match operation.as_str() {
            "setup" => {
                let manifest = decode_setup(&data)?;
                receiver.accept(Frame::Manifest(manifest.clone()))?;
                if receiver.manifest().is_some_and(|active| active.id == manifest.id) {
                    setup = Some(manifest.id);
                }
            }
            "frame" => receiver.accept(Frame::decode(&data)?)?,
            "repair" => {
                for frame in serde_json::from_str::<Vec<Frame>>(&data)? {
                    receiver.accept(frame)?;
                }
            }
            "status" | "request" => {}
            "verify" => receiver.verify()?,
            _ => anyhow::bail!("Unknown scan operation"),
        }
        let missing = if operation == "request" {
            Some(receiver.missing()?)
        } else {
            None
        };
        let Some(manifest) = receiver.manifest() else {
            return Ok(json!({"active": true}));
        };
        let mut status = json!({
            "active": true,
            "name": manifest.name, "count": manifest.chunk_count(), "received": receiver.received(),
            "bytes": manifest.bytes, "receivedBytes": receiver.received_bytes(),
            "complete": receiver.is_complete(), "repair": manifest.repair, "missing": missing, "host": manifest.host,
        });
        if let Some(id) = setup {
            status["setup"] = json!(id);
        }
        Ok(status)
    })()
    .unwrap_or_else(|error| json!({"error": error.to_string()}));
    env.new_string(reply.to_string())
        .map_or(std::ptr::null_mut(), JString::into_raw)
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_moloshare_ScanActivity_nativePairLink(
    mut env: JNIEnv,
    _: JClass,
    value: JString,
) -> jni::sys::jboolean {
    let value = env.get_string(&value).ok().map(String::from);
    u8::from(value.as_deref().and_then(local_link).is_some())
}
