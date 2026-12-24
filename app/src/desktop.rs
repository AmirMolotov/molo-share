use crate::{
    Page,
    playback::{self, Playback, qr_pixels},
    ui::*,
};
use anyhow::{Context, Result, ensure};
use molo_share_core::{
    Entry, Transfer, local_inbox_link, local_link,
    optical::Broadcast,
    server::{self, Share},
};
use rune::{
    El, FileDialogOptions, Pixels, TextEdit, TextStyle, Tx, Waker, col, row, spacer, text_input,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Duration,
};

const PORT: u16 = 48732;

pub struct State {
    pub page: Page,
    pub notice: Option<(String, bool)>,
    pub dark_mode: bool,
    pub gallery_letter: Option<usize>,
    pub gallery_letter_until: Option<std::time::Instant>,
    #[cfg(windows)]
    gallery_previews: crate::desktop_thumbnail::GalleryPreviews,
    #[cfg(windows)]
    remote: Option<crate::desktop_remote::RemoteSession>,
    #[cfg(windows)]
    remote_connected: bool,
    #[cfg(windows)]
    remote_diagnostics: Option<String>,
    appearance: Option<PathBuf>,
    share: Option<Share>,
    config: Option<PathBuf>,
    relative: String,
    entries: Vec<Entry>,
    link: Option<String>,
    pairing: Option<Pixels>,
    playback: Option<Playback>,
    fps: u32,
    frame_bytes: u64,
    preparing: Option<mpsc::Receiver<Result<Broadcast>>>,
    destination: TextEdit,
    sending: Option<mpsc::Receiver<Result<String>>>,
    waker: Option<Waker>,

    activity: Vec<Transfer>,
    connected_devices: Vec<String>,
    inbox: Vec<Entry>,
    inbox_menu: Option<(String, rune::PointerPress)>,
    next_activity: f64,
}

impl State {
    pub fn new() -> Self {
        let mut state = Self {
            page: Page::Connect,
            notice: None,
            dark_mode: false,
            gallery_letter: None,
            gallery_letter_until: None,
            #[cfg(windows)]
            gallery_previews: Default::default(),
            #[cfg(windows)]
            remote: None,
            #[cfg(windows)]
            remote_connected: false,
            #[cfg(windows)]
            remote_diagnostics: None,
            appearance: None,
            share: None,
            config: None,
            relative: String::new(),
            entries: Vec::new(),
            link: None,
            pairing: None,
            playback: None,
            fps: 6,
            frame_bytes: playback::DEFAULT_FRAME_BYTES,
            preparing: None,
            destination: TextEdit::new(""),
            sending: None,
            waker: None,

            activity: Vec::new(),
            connected_devices: Vec::new(),
            inbox: Vec::new(),
            inbox_menu: None,
            next_activity: 0.0,
        };
        if let Err(error) = state.restore() {
            state.problem(error);
        }
        state
    }

    fn restore(&mut self) -> Result<()> {
        let data = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(dirs::data_local_dir)
            .context("Windows local app data is unavailable")?
            .join("Molo Share");
        let config = data.join("shared-folder.json");
        let appearance = data.join("appearance");
        self.dark_mode = fs::read_to_string(&appearance).is_ok_and(|value| value.trim() == "dark");
        self.appearance = Some(appearance);
        #[cfg(windows)]
        let thumbnails: Option<server::ThumbnailProvider> = Some(crate::desktop_thumbnail::network_thumbnail);
        #[cfg(not(windows))]
        let thumbnails = None;
        self.share = Some(Share::start_with_thumbnails(data.join("Inbox"), PORT, thumbnails)?);
        self.config = Some(config.clone());
        match fs::read(&config) {
            Ok(saved) => {
                let folder: PathBuf = serde_json::from_slice(&saved)?;
                self.share
                    .as_ref()
                    .unwrap()
                    .set_folder(Some(&folder))
                    .context(
                        "The remembered folder is unavailable. Choose it again to resume sharing.",
                    )?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.refresh_link()?;
        self.load(String::new());
        self.refresh_inbox();
        Ok(())
    }

    fn problem(&mut self, error: impl std::fmt::Display) {
        self.notice = Some((error.to_string(), true));
    }

    fn refresh_link(&mut self) -> Result<()> {
        let link = self.share.as_ref().and_then(Share::link);
        if self.link != link {
            self.pairing = link.as_deref().map(qr_pixels).transpose()?;
            self.link = link;
        }
        Ok(())
    }

    fn load(&mut self, relative: String) {
        self.gallery_letter = None;
        #[cfg(windows)]
        self.gallery_previews.reset();
        self.relative = relative;
        self.entries.clear();
        if let Some(root) = self.share.as_ref().and_then(Share::folder) {
            match server::list(&root, &self.relative) {
                Ok(entries) => self.entries = entries,
                Err(error) => self.problem(format!("Could not open this folder. {error}")),
            }
        }
    }

    fn refresh_inbox(&mut self) {
        if let Some(share) = &self.share
            && let Ok(mut entries) = server::list(&share.inbox, "")
        {
            entries.retain(|entry| !entry.directory);
            entries.sort_by_cached_key(|entry| {
                std::cmp::Reverse(
                    fs::metadata(share.inbox.join(&entry.path))
                        .and_then(|meta| meta.modified())
                        .ok(),
                )
            });
            self.inbox = entries;
        }
    }

    fn open_inbox_file(&mut self, path: &str) {
        if let Err(error) = self.inbox_file(path).and_then(|file| open_received(&file)) {
            self.problem(error);
        }
    }

    fn inbox_file(&self, path: &str) -> Result<PathBuf> {
        let share = self.share.as_ref().context("The inbox is unavailable")?;
        let file = server::resolve(&share.inbox, path).context("This received file is unavailable")?;
        ensure!(file.is_file(), "This received file is unavailable");
        Ok(file)
    }

    fn reveal_inbox_file(&mut self, path: &str) {
        let result = self
            .inbox_file(path)
            .and_then(|file| reveal_received(&file));
        if let Err(error) = result {
            self.problem(error);
        }
    }

    fn open_shared_file(&mut self, path: &str) {
        let result = self
            .share
            .as_ref()
            .and_then(Share::folder)
            .context("The folder is unavailable")
            .and_then(|root| server::resolve(&root, path).map_err(Into::into))
            .and_then(|file| open::that(file).map_err(Into::into));
        if let Err(error) = result {
            self.problem(error);
        }
    }

    fn change_folder(&mut self, path: Option<&Path>) -> Result<()> {
        let share = self
            .share
            .as_ref()
            .context("Restart Molo Share to reconnect the file server")?;
        let config = self
            .config
            .as_ref()
            .context("Windows local app data is unavailable")?;
        let previous = share.folder();
        share.set_folder(path)?;
        let saved = match share.folder() {
            Some(folder) => (|| -> Result<()> {
                let mut file = tempfile::NamedTempFile::new_in(config.parent().unwrap())?;
                file.write_all(&serde_json::to_vec(&folder)?)?;
                file.persist(config)?;
                Ok(())
            })(),
            None => match fs::remove_file(config) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            },
        };
        if let Err(error) = saved {
            let _ = share.set_folder(previous.as_deref());
            self.refresh_link()?;
            return Err(error.context("Could not save your sharing preference"));
        }
        self.notice = None;
        self.refresh_link()?;
        self.load(String::new());
        Ok(())
    }

    fn start_transfer(&mut self, path: &Path) -> Result<()> {
        ensure!(
            self.preparing.is_none(),
            "Wait for the current file to finish preparing"
        );
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .context("The filename is unsupported")?
            .to_owned();
        let path = path.to_owned();
        let origin = self.share.as_ref().and_then(Share::origin);
        let frame_bytes = self.frame_bytes;
        let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into());
        let wake = self.waker.clone();
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("molo-prepare-qr".into())
            .spawn(move || {
                let result = open_transfer_file(&path)
                    .context("Could not read the file for QR transfer")
                    .and_then(|file| Broadcast::new(name, file, origin, frame_bytes))
                    .map(|transfer| transfer.with_host(&host));
                let _ = send.send(result);
                if let Some(wake) = wake {
                    wake();
                }
            })?;
        self.stop_transfer();
        self.preparing = Some(receive);
        self.notice = None;
        self.page = Page::Offline;
        Ok(())
    }

    fn play_transfer(&mut self, broadcast: Broadcast, tx: &mut Tx) -> Result<()> {
        let broadcast = Arc::new(broadcast);
        self.playback = Some(Playback::new(broadcast.clone(), self.fps)?);
        if let Some(share) = &self.share {
            share.set_broadcast(Some(broadcast));
        }
        self.notice = None;
        tx.instant();
        Ok(())
    }

    fn stop_transfer(&mut self) {
        if let Some(share) = &self.share {
            share.set_broadcast(None);
        }
        self.playback = None;
    }
}

pub fn change_appearance(state: &mut State, dark: bool) {
    state.dark_mode = dark;
    let result = (|| -> Result<()> {
        let path = state
            .appearance
            .as_ref()
            .context("Preferences directory unavailable")?;
        let parent = path.parent().context("Preferences directory unavailable")?;
        fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        temporary.write_all(if dark { b"dark" } else { b"light" })?;
        temporary.persist(path)?;
        Ok(())
    })();
    if let Err(error) = result {
        state.problem(error.context("Could not save your appearance preference"));
    }
}

fn open_transfer_file(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        // Keep the bytes stable from the initial checksum until broadcasting ends.
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

pub fn setup(state: &mut State, waker: Waker) {
    #[cfg(windows)]
    state.gallery_previews.start(waker.clone());
    state.waker = Some(waker);
}

pub fn poll(state: &mut State, now: f64, tx: &mut Tx) -> bool {
    let preparation = state.preparing.as_ref().map(mpsc::Receiver::try_recv);
    let mut updated = match preparation {
        Some(Ok(result)) => {
            state.preparing = None;
            if let Err(error) = result.and_then(|broadcast| state.play_transfer(broadcast, tx)) {
                state.problem(error);
            }
            true
        }
        Some(Err(mpsc::TryRecvError::Disconnected)) => {
            state.preparing = None;
            state.problem("The file could not be prepared. Choose it again to retry.");
            true
        }
        _ => false,
    };
    updated |= expire_gallery_letter(state);
    #[cfg(windows)]
    {
        updated |= state.gallery_previews.poll();
        if state.remote.as_ref().is_some_and(|session| session.ended()) {
            state.remote_diagnostics = state.remote.take().map(|session| session.diagnostics());
            updated = true;
        }
        let connected = state.remote.as_ref().is_some_and(|session| session.connected());
        if state.remote_connected != connected {
            state.remote_connected = connected;
            updated = true;
        }
    }
    if let Some(result) = state.sending.as_ref().map(mpsc::Receiver::try_recv) {
        match result {
            Ok(result) => {
                state.sending = None;
                match result {
                    Ok(name) => state.notice = Some((format!("Sent {name}."), false)),
                    Err(error) => state.problem(error),
                }
                updated = true;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                state.sending = None;
                state.problem("The transfer stopped. Choose the file again to retry.");
                updated = true;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    if now >= state.next_activity {
        state.next_activity = now + 0.4;
        if let Some(share) = &state.share {
            let devices = share.connected_devices();
            if devices != state.connected_devices {
                state.connected_devices = devices;
                updated = true;
            }
            let activity = share.transfers();
            if activity != state.activity {
                let completed = |items: &[Transfer]| {
                    items
                        .iter()
                        .find(|item| item.complete)
                        .map(|item| item.id.clone())
                };
                if completed(&activity) != completed(&state.activity) {
                    state.refresh_inbox();
                }
                state.activity = activity;
                updated = true;
            }
        }
    }
    tx.wake_at_key(rune::WakeKey::new(4), state.next_activity);
    if state.page == Page::Offline
        && let Some(playback) = &mut state.playback
    {
        match playback.tick(now, tx) {
            Ok(changed) => updated |= changed,
            Err(error) => {
                state.stop_transfer();
                state.problem(error);
                updated = true;
            }
        }
    }
    updated
}

pub fn on_key(state: &mut State, key: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if key.key == rune::Key::Escape && state.inbox_menu.take().is_some() {
        return true;
    }
    if key.key == rune::Key::Escape && state.page != Page::Connect {
        state.page = Page::Connect;
        tx.instant();
        tx.scroll_to_instant("content-scroll", 0.0, 0.0);
        return true;
    }
    false
}

pub fn status(state: &State) -> (&'static str, bool) {
    if state.link.is_some() {
        match state.connected_devices.len() {
            0 => ("Sharing on Wi-Fi / LAN", true),
            1 => ("1 device connected", true),
            _ => ("Devices connected", true),
        }
    } else if state.share.as_ref().and_then(Share::folder).is_some() {
        ("Waiting for a network", false)
    } else {
        ("Sharing off", false)
    }
}

pub fn gallery_files(state: &State) -> &[Entry] {
    if state.page == Page::Files {
        &state.entries
    } else {
        &[]
    }
}

fn choose_folder(_: &mut State, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Choose a folder to share".into(),
        ..FileDialogOptions::default()
    };
    tx.open_folder(options, |state: &mut State, answer, tx| match answer {
        Ok(Some(path)) => {
            if let Err(error) = state.change_folder(Some(&path)) {
                state.problem(error);
            } else {
                tx.scroll_to_instant("content-scroll", 0.0, 0.0);
            }
        }
        Ok(None) => {}
        Err(error) => state.problem(error),
    });
}

fn choose_file(_: &mut State, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Choose a file for offline QR".into(),
        ..FileDialogOptions::default()
    };
    tx.open_file(options, |state: &mut State, answer, tx| match answer {
        Ok(Some(path)) => {
            if let Err(error) = state.start_transfer(&path) {
                state.problem(error);
            } else {
                tx.instant();
                tx.scroll_to_instant("content-scroll", 0.0, 0.0);
            }
        }
        Ok(None) => {}
        Err(error) => state.problem(error),
    });
}

pub fn content(state: &State, workspace: Workspace) -> El {
    match state.page {
        Page::Files => files(state, workspace),
        Page::Offline => connect_subpage(offline(state, workspace.compact(), workspace.scale)),
        Page::Connect => connect(state, workspace),
        Page::Transfers => connect_subpage(inbox(state)),
        Page::Preferences => preferences(state),
    }
}

fn connect_subpage(content: El) -> El {
    col().w_full().gap(8.0)
        .child(button("back-to-connect", "Connect", "back", false, |state, tx| {
            state.page = Page::Connect;
            tx.scroll_to_instant("content-scroll", 0.0, 0.0);
        }))
        .child(content)
}

#[cfg(windows)]
fn begin_remote(state: &mut State, _: &mut Tx) {
    let result = (|| {
        let origin = state.share.as_ref().and_then(Share::origin).context("Connect this PC to your local network first.")?;
        let host = origin.strip_prefix("http://").and_then(|value| value.rsplit_once(':'))
            .and_then(|(address, _)| address.parse().ok()).context("Windows has no local IPv4 address.")?;
        let waker = state.waker.clone().context("Remote Control is still starting.")?;
        crate::desktop_remote::RemoteSession::start(host, waker)
    })();
    match result {
        Ok(session) => { state.notice = None; state.remote = Some(session); }
        Err(error) => state.problem(error),
    }
}

#[cfg(windows)]
pub fn remote_indicator(state: &State) -> Option<El> {
    let remote = state.remote.as_ref().filter(|_| state.remote_connected)?;
    Some(
        row().w_full().px(14.0).center_y().gap(9.0).fill(accent_surface())
            .child(label(format!("{} · Remote Control", remote.device_name()), 13.0, ink()).truncate())
            .child(spacer())
            .child(button("disconnect-remote", "Stop Remote Control", "stop", false, |state, _| {
                state.remote_diagnostics = state.remote.take().map(|session| session.diagnostics());
                state.remote_connected = false;
            }))
    )
}

#[cfg(windows)]
fn remote_card(state: &State) -> El {
    let card = panel().padding(14.0).gap(8.0).fill(accent_surface())
        .child(row().w_full().center_y().gap(6.0)
            .child(label("Remote Control", 18.0, ink()))
            .child(spacer())
            .child(if state.remote.is_some() || state.remote_diagnostics.is_some() {
                icon_button("copy-remote-diagnostics", "Copy Remote Control diagnostics", "copy", |state, tx| {
                    if let Some(report) = state.remote.as_ref().map(|session| session.diagnostics())
                        .or_else(|| state.remote_diagnostics.clone())
                    {
                        tx.copy(report);
                        state.notice = Some(("Remote Control diagnostics copied.".into(), false));
                    }
                })
            } else {
                col()
            }));
    let Some(session) = &state.remote else {
        return card
            .child(body("Let a nearby Android device view and control this PC."))
            .child(button("start-remote", "Show Remote Control QR", "scan", true, begin_remote));
    };
    if state.remote_connected {
        card.child(body(format!("{} connected", session.device_name())))
    } else {
        card.child(body("On Android, open Connect and scan this code. It expires in 3 minutes."))
            .child(playback::qr_view("remote-qr", &session.qr, 184.0, "One-time Remote Control pairing QR"))
            .child(button("cancel-remote", "Cancel pairing", "close", false, |state, _| state.remote = None))
    }
}

fn connect(state: &State, workspace: Workspace) -> El {
    let receive = panel()
        .padding(14.0)
        .gap(8.0)
        .fill(accent_surface())
        .child(label("Receive on this PC", 18.0, ink()))
        .child(body(
            "Send this inbox link to a phone or PC on your network.",
        ))
        .child(button(
            "copy-inbox-link",
            "Copy inbox link",
            "copy",
            true,
            |state, tx| {
                if let Some(link) = state.share.as_ref().and_then(Share::inbox_link) {
                    tx.copy(link);
                    state.notice = Some(("Inbox link copied.".into(), false));
                } else {
                    state.problem("Connect this PC to your local network to create an inbox link.");
                }
            },
        ));
    let mut send = panel()
        .padding(14.0)
        .gap(8.0)
        .child(label("Send to another PC", 18.0, ink()))
        .child(
            text_input(&state.destination, TextStyle::new(14.0, 400.0))
                .key("inbox-address")
                .single_line()
                .w_full()
                .padding(9.0)
                .radius(11.0)
                .fill(paper())
                .color(ink())
                .placeholder("Paste the other PC’s inbox link", muted())
                .label("Destination inbox link")
                .on_edit(|state: &mut State| &mut state.destination),
        );
    if state.sending.is_some() {
        send = send.child(body("Sending file…"));
    } else {
        send = send.child(button(
            "send-to-pc",
            "Choose file to send",
            "upload",
            true,
            choose_remote_file,
        ));
    }
    let cards = if workspace.compact() {
        col().w_full().gap(10.0).child(receive).child(send)
    } else {
        row()
            .w_full()
            .gap(10.0)
            .child(receive.w(0.0).grow(1.0))
            .child(send.w(0.0).grow(1.0))
    };
    let tools = row().w_full().gap(7.0).flex_wrap()
        .child(button("offline", "Offline QR", "qr", false, |state, tx| {
            state.page = Page::Offline;
            tx.scroll_to_instant("content-scroll", 0.0, 0.0);
        }))
        .child(button("transfers", "Inbox", "inbox", false, |state, tx| {
            state.refresh_inbox();
            state.page = Page::Transfers;
            tx.scroll_to_instant("content-scroll", 0.0, 0.0);
        }));
    let pairing = pairing(state);
    #[cfg(windows)]
    let pairing = if workspace.compact() {
        col().w_full().gap(10.0).child(pairing).child(remote_card(state))
    } else {
        row().w_full().gap(10.0).child(pairing.w(0.0).grow(1.0))
            .child(remote_card(state).w(0.0).grow(1.0))
    };
    col()
        .w_full()
        .gap(12.0)
        .child(heading(
            "Connect",
            "Pair and share with devices on your local network.",
        ))
        .child(pairing)
        .child(tools)
        .child(cards)
}

fn upload_address(value: &str) -> Option<String> {
    let mut url = local_inbox_link(value.trim()).or_else(|| local_link(value.trim()))?;
    let path = format!("{}/upload", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Some(url.into())
}

fn choose_remote_file(state: &mut State, tx: &mut Tx) {
    if state.sending.is_some() {
        return;
    }
    let Some(address) = upload_address(&state.destination.text) else {
        state.problem("Paste the inbox link from the other PC first.");
        tx.focus("inbox-address", true);
        return;
    };
    let options = FileDialogOptions {
        title: "Choose a file to send".into(),
        ..FileDialogOptions::default()
    };
    tx.open_file(options, move |state: &mut State, answer, _| match answer {
        Ok(Some(path)) => {
            if let Err(error) = send_file(state, address, path) {
                state.problem(error);
            }
        }
        Ok(None) => {}
        Err(error) => state.problem(error),
    });
}

fn send_file(state: &mut State, address: String, path: PathBuf) -> Result<()> {
    let (send, receive) = mpsc::channel();
    let wake = state.waker.clone();
    std::thread::Builder::new()
        .name("molo-send-file".into())
        .spawn(move || {
            let result = upload_file(&address, &path);
            let _ = send.send(result);
            if let Some(wake) = wake {
                wake();
            }
        })?;
    state.sending = Some(receive);
    state.notice = None;
    Ok(())
}

fn upload_file(address: &str, path: &Path) -> Result<String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("Unsupported filename")?;
    let mut file = open_transfer_file(path).context("Could not read the file")?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Choose a regular file");
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_per_read(Some(Duration::from_secs(20)))
        .timeout_per_write(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build();
    let agent: ureq::Agent = config.into();
    let response = agent
        .post(address)
        .query("name", name)
        .header("Content-Type", "application/octet-stream")
        .header("Content-Length", metadata.len().to_string())
        .send(ureq::SendBody::from_reader(&mut file))
        .map_err(|_| {
            anyhow::anyhow!(
                "Could not send the file. Check that the other PC is still on the same network."
            )
        })?;
    match response.status().as_u16() {
        201 => Ok(name.into()),
        404 => anyhow::bail!("The inbox link expired. Copy a current link from the other PC."),
        400 => anyhow::bail!("The other PC could not accept this filename or file."),
        _ => anyhow::bail!("The other PC could not save the file. Check its inbox and storage."),
    }
}

fn inbox(state: &State) -> El {
    let count = state.inbox.len();
    let mut list = panel().padding(10.0).gap(4.0);
    for entry in state.inbox.iter() {
        list = list.child(received_row("inbox", entry));
    }
    if count == 0 {
        list = list.child(body("Files sent to this PC appear here."));
    }
    col()
        .w_full()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(label("Inbox", 27.0, ink()))
                .child(spacer())
                .child(icon_button(
                    "refresh-inbox",
                    "Refresh inbox",
                    "refresh",
                    |state, _| state.refresh_inbox(),
                ))
                .child(icon_button(
                    "open-inbox",
                    "Open inbox in File Explorer",
                    "open",
                    |state, _| {
                        let result = state
                            .share
                            .as_ref()
                            .context("The inbox is unavailable")
                            .and_then(|share| open::that(&share.inbox).map_err(Into::into));
                        if let Err(error) = result {
                            state.problem(error);
                        }
                    },
                )),
        )
        .child(list)
}

pub fn activity(state: &State, compact: bool) -> El {
    let mut card = panel().padding(10.0).gap(6.0).fill(rail()).child(
        row()
            .w_full()
            .center_y()
            .gap(5.0)
            .child(label("Activity", 13.0, ink()))
            .child(spacer())
            .child(
                icon_button("activity-inbox", "Show inbox", "inbox", |state, tx| {
                    state.refresh_inbox();
                    state.page = Page::Transfers;
                    tx.scroll_to_instant("content-scroll", 0.0, 0.0);
                })
                .size(34.0, 34.0),
            ),
    );
    let active = state.activity.iter().filter(|item| !item.complete);
    for item in active.take(if compact { 1 } else { 3 }) {
        card = card.child(transfer_progress(item));
    }
    for entry in state.inbox.iter().take(if compact { 1 } else { 4 }) {
        card = card.child(received_row("recent", entry));
    }
    if state.inbox.is_empty() && state.activity.is_empty() {
        card = card.child(label("No incoming files yet", 11.0, muted()));
    }
    card
}

fn received_row(prefix: &str, entry: &Entry) -> El {
    let path = entry.path.clone();
    let selected = path.clone();
    recent_row(
        format!("{prefix}-{path}"),
        &entry.name,
        entry.bytes,
        move |state, _| state.open_inbox_file(&path),
    )
    .on_secondary_press(move |state: &mut State, point, tx| {
        state.inbox_menu = Some((selected.clone(), point));
        tx.focus("show-received-in-explorer", false);
    })
}

pub fn inbox_menu(state: &State, view: El) -> El {
    let Some((path, point)) = state.inbox_menu.as_ref() else {
        return view;
    };
    let path = path.clone();
    view.child(
        panel()
            .key("inbox-context-menu")
            .role("menu")
            .anchored_rect([point.x, point.y, 0.0, 0.0], rune::Side::Bottom, rune::Align::Start, 2.0)
            .modal(true, |state: &mut State| state.inbox_menu = None)
            .size(180.0, 54.0)
            .padding(6.0)
            .radius(15.0)
            .fill(surface())
            .border(1.0, outline())
            .child(button(
                "show-received-in-explorer",
                "Show in Explorer",
                "folder",
                false,
                move |state, _| {
                    state.inbox_menu = None;
                    state.reveal_inbox_file(&path);
                },
            ).role("menuitem")),
    )
}

#[cfg(windows)]
use crate::desktop_shell::{open_received, reveal_received};

#[cfg(not(windows))]
fn open_received(path: &Path) -> Result<()> {
    Ok(open::that(path)?)
}

#[cfg(not(windows))]
fn reveal_received(path: &Path) -> Result<()> {
    Ok(open::that(path.parent().context("The inbox is unavailable")?)?)
}

fn pairing(state: &State) -> El {
    let mut card = panel()
        .fill(accent_surface())
        .child(label("Connect a device", 22.0, ink()));
    if let (Some(link), Some(qr)) = (state.link.as_ref(), state.pairing.as_ref()) {
        if !state.connected_devices.is_empty() {
            let names = state.connected_devices.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            let remaining = state.connected_devices.len().saturating_sub(3);
            let names = if remaining == 0 { names } else { format!("{names} +{remaining}") };
            card = card.child(label("Connected devices", 14.0, ink()))
                .child(body(names).key("connected-phones"));
        }
        card = card
            .child(body(
                "Scan this code in Molo Share for Android or with another device’s camera.",
            ))
            .child(row().w_full().justify_center().child(playback::qr_view(
                "pairing-code",
                qr,
                208.0,
                "Pairing QR code",
            )))
            .child(label(
                link.split("/s/").next().unwrap_or(link),
                13.0,
                muted(),
            ))
            .child(button(
                "copy-link",
                "Copy link",
                "copy",
                false,
                |state, tx| {
                    if let Some(link) = &state.link {
                        tx.copy(link.clone());
                        state.notice = Some(("Share link copied.".into(), false));
                    }
                },
            ));
    } else {
        let description = if state.share.as_ref().and_then(Share::folder).is_some() {
            "Connect Windows to your local network, then select Refresh."
        } else {
            "Choose a folder to generate your pairing QR and browser link."
        };
        card = card.child(body(description));
    }
    card
}

fn files(state: &State, workspace: Workspace) -> El {
    let folder = state.share.as_ref().and_then(Share::folder);
    let Some(folder) = folder else {
        return col()
            .w_full()
            .gap(12.0)
            .child(heading(
                "Shared files",
                "Choose a folder for nearby devices.",
            ))
            .child(
                panel()
                    .fill(accent_surface())
                    .max_w(500.0)
                    .child(icon_badge("folder"))
                    .child(label("No folder shared", 20.0, ink()))
                    .child(button(
                        "choose-folder",
                        "Choose folder",
                        "folder",
                        true,
                        choose_folder,
                    )),
            );
    };

    let name = folder
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Shared folder");
    let title = state
        .relative
        .rsplit('/')
        .next()
        .filter(|path| !path.is_empty())
        .unwrap_or(name);
    let path = if state.relative.is_empty() {
        display_path(&folder)
    } else {
        format!("{name} / {}", state.relative.replace('/', " / "))
    };
    let mut toolbar = row().w_full().center_y().gap(6.0);
    if !state.relative.is_empty() {
        toolbar = toolbar.child(icon_button("up", "Up a folder", "back", |state, tx| {
            let parent = state
                .relative
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent);
            state.load(parent.into());
            tx.scroll_to_instant("content-scroll", 0.0, 0.0);
        }));
    }
    toolbar = toolbar
        .child(
            col()
                .w(0.0)
                .min_w(0.0)
                .grow(1.0)
                .gap(2.0)
                .child(label(title, 28.0, ink()).truncate())
                .child(label(path, 11.0, muted()).elide_middle()),
        )
        .child(icon_button(
            "choose-folder",
            "Change shared folder",
            "folder",
            choose_folder,
        ))
        .child(icon_button(
            "refresh",
            "Refresh files",
            "refresh",
            |state, _| {
                state.notice = None;
                let _ = state.refresh_link();
                state.load(state.relative.clone());
            },
        ))
        .child(icon_button(
            "stop-sharing",
            "Stop sharing",
            "stop",
            |state, _| {
                if let Err(error) = state.change_folder(None) {
                    state.problem(error);
                }
            },
        ));

    let count = state.entries.len();
    let tiles = gallery_entries(&state.entries).into_iter().map(|entry| {
        let path = entry.path.clone();
        if entry.directory {
            folder_tile(entry, gallery_cover(state, entry), move |state, tx| {
                state.load(path.clone());
                tx.scroll_to_instant("content-scroll", 0.0, 0.0);
            })
        } else {
            let send = icon_button(
                format!("qr-{path}"),
                format!("Send {} by QR", entry.name),
                "qr",
                move |state, tx| {
                    let result = state
                        .share
                        .as_ref()
                        .and_then(Share::folder)
                        .context("The folder is unavailable")
                        .and_then(|root| server::resolve(&root, &path).map_err(Into::into))
                        .and_then(|full| state.start_transfer(&full));
                    if let Err(error) = result {
                        state.problem(error);
                    } else {
                        tx.instant();
                        tx.scroll_to_instant("content-scroll", 0.0, 0.0);
                    }
                },
            );
            if entry.video {
                let path = entry.path.clone();
                let cover = gallery_cover(state, entry)
                    .label(format!("Play {}", entry.name))
                    .press_scale(0.98)
                    .press_scale_snap_reduced_motion(true)
                    .on_press(move |state: &mut State| state.open_shared_file(&path));
                media_tile(entry, cover, send)
            } else {
                let path = entry.path.clone();
                entry_tile_with_action(entry, Some(send))
                    .label(format!("Open {}", entry.name))
                    .on_press(move |state: &mut State| state.open_shared_file(&path))
            }
        }
    });
    let count_label = format!("{count} {}", if count == 1 { "item" } else { "items" });
    col()
        .w_full()
        .gap(10.0)
        .child(panel().padding(11.0).fill(accent_surface()).child(toolbar))
        .child(label(count_label, 12.0, muted()))
        .child(if count == 0 {
            panel().child(body("This folder is empty."))
        } else {
            file_grid(tiles, workspace.columns())
        })
}

fn gallery_cover(_state: &State, entry: &Entry) -> El {
    #[cfg(windows)]
    let pixels = _state.gallery_previews.get(&entry.path);
    #[cfg(not(windows))]
    let pixels = None;
    let cover = if entry.directory {
        folder_cover(pixels)
    } else {
        media_cover(pixels, true)
    };
    #[cfg(windows)]
    let cover = {
        let path = entry.path.clone();
        let directory = entry.directory;
        cover.key(format!("gallery-preview-{path}")).on_visible(
            move |state: &mut State, visible, _| {
                if visible && let Some(root) = state.share.as_ref().and_then(Share::folder) {
                    state.gallery_previews.request(root, &path, directory);
                }
            },
        )
    };
    cover
}

pub(super) fn display_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).into()
    }
}

fn offline(state: &State, compact: bool, scale: f32) -> El {
    let section = col().w_full().gap(20.0).child(heading(
        "Offline QR",
        "Send a file from this screen to an Android camera.",
    ));
    if let Some(playback) = &state.playback {
        return section.child(playback::interface(
            playback,
            compact,
            scale,
            choose_file,
            |state, _| {
                if let Some(playback) = &mut state.playback {
                    playback.toggle_pause();
                }
            },
            |state, _| state.stop_transfer(),
            |state, fps| {
                state.fps = fps;
                if let Some(playback) = &mut state.playback {
                    playback.set_speed(fps);
                }
            },
        ));
    }
    let card = panel().child(icon_badge("qr"));
    section.child(if state.preparing.is_some() {
        card.child(label("Preparing file…", 20.0, ink()))
            .child(body("Checking the file before broadcasting."))
    } else {
        card.child(label("Send a file", 22.0, ink()))
            .child(body(
                "Choose a file and open the Offline QR scanner on the receiving phone.",
            ))
            .child(playback::frame_size_controls(
                state.frame_bytes,
                |state, bytes| state.frame_bytes = bytes,
            ))
            .child(button(
                "choose-optical",
                "Choose a file",
                "folder",
                true,
                choose_file,
            ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_a_file_to_a_windows_inbox_over_http() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let inbox = scratch.path().join("inbox");
        let share = Share::start(inbox.clone(), 0)?;
        let Some(link) = share.inbox_link() else {
            return Ok(());
        };
        let address = upload_address(&link).context("Expected a local inbox address")?;
        assert!(upload_address("http://8.8.8.8/").is_none());
        let file = scratch.path().join("Weekend #1.bin");
        let bytes = vec![0x92; 192 * 1024];
        fs::write(&file, &bytes)?;
        assert_eq!(upload_file(&address, &file)?, "Weekend #1.bin");
        assert_eq!(fs::read(inbox.join("Weekend #1.bin"))?, bytes);
        assert!(share.transfers().iter().any(|transfer| transfer.complete));
        Ok(())
    }
}
