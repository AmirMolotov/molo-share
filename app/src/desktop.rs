use crate::{
    Page,
    playback::{self, Playback, qr_pixels},
    ui::*,
};
use anyhow::{Context, Result, ensure};
use molo_share_core::{
    Entry, Transfer, local_link,
    discovery::{self, Session},
    optical::Broadcast,
    server::{self, Share, SharedFile},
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

enum DiscoveryResult {
    Sessions(Vec<Session>),
    Joined(String),
}

pub struct State {
    pub generate_menu: bool,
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
    #[cfg(windows)]
    remote_viewer: Option<crate::desktop_remote::viewer::Viewer>,
    #[cfg(windows)]
    scanned_remote: Option<mpsc::Receiver<String>>,
    #[cfg(windows)]
    scanner: Option<crate::desktop_web::EmbeddedPage>,
    #[cfg(windows)]
    camera_picker: bool,
    #[cfg(windows)]
    camera_query: Option<mpsc::Receiver<Result<Vec<String>>>>,
    #[cfg(windows)]
    cameras: Option<Result<Vec<String>>>,
    #[cfg(windows)]
    workspace_view: Option<crate::desktop_web::EmbeddedPage>,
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
    sessions: Option<Vec<Session>>,
    selected_session: Option<Session>,
    share_password: TextEdit,
    discovery_task: Option<mpsc::Receiver<Result<DiscoveryResult>>>,
    saving_shared: Option<mpsc::Receiver<Result<String>>>,
    waker: Option<Waker>,

    activity: Vec<Transfer>,
    connected_devices: Vec<String>,
    inbox: Vec<Entry>,
    shared_files: Vec<SharedFile>,
    inbox_menu: Option<(String, rune::PointerPress)>,
    pub direct_notice: Option<SharedFile>,
    direct_files: Vec<SharedFile>,
    next_activity: f64,
}

impl State {
    pub fn new() -> Self {
        let mut state = Self {
            generate_menu: false,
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
            #[cfg(windows)]
            remote_viewer: None,
            #[cfg(windows)]
            scanned_remote: None,
            #[cfg(windows)]
            scanner: None,
            #[cfg(windows)]
            camera_picker: false,
            #[cfg(windows)]
            camera_query: None,
            #[cfg(windows)]
            cameras: None,
            #[cfg(windows)]
            workspace_view: None,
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
            sessions: None,
            selected_session: None,
            share_password: TextEdit::new("").secure(),
            discovery_task: None,
            saving_shared: None,
            waker: None,

            activity: Vec::new(),
            connected_devices: Vec::new(),
            inbox: Vec::new(),
            shared_files: Vec::new(),
            inbox_menu: None,
            direct_notice: None,
            direct_files: Vec::new(),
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
        self.config = Some(config.clone());
        self.refresh_inbox();
        #[cfg(windows)]
        let thumbnails: Option<server::ThumbnailProvider> = Some(crate::desktop_thumbnail::network_thumbnail);
        #[cfg(not(windows))]
        let thumbnails = None;
        let share = Share::start_with_thumbnails(data.join("Inbox"), PORT, thumbnails)?;
        #[cfg(windows)]
        share.set_browser_remote(crate::desktop_remote::RemoteSession::browser_handler(None));
        let discovery = share.enable_discovery("Windows PC");
        self.share = Some(share);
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
        discovery.context("This PC could not advertise its share on the local network")?;
        Ok(())
    }

    fn problem(&mut self, error: impl std::fmt::Display) {
        self.notice = Some((error.to_string(), true));
    }

    fn discover(&mut self, task: impl FnOnce() -> Result<DiscoveryResult> + Send + 'static) {
        let (send, receive) = mpsc::channel();
        let waker = self.waker.clone();
        self.notice = None;
        self.discovery_task = Some(receive);
        std::thread::spawn(move || {
            let _ = send.send(task());
            if let Some(waker) = waker {
                waker();
            }
        });
    }

    fn refresh_link(&mut self) -> Result<()> {
        let link = self.share.as_ref().and_then(Share::link);
        if self.link != link {
            self.pairing = link.as_deref()
                .map(|link| {
                    let canonical = local_link(link);
                    qr_pixels(canonical.as_ref().map_or(link, |url| url.as_str()))
                })
                .transpose()?;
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
        if let Some(inbox) = self.inbox_directory()
            && let Ok(mut entries) = server::list(&inbox, "")
        {
            entries.retain(|entry| !entry.directory);
            entries.sort_by_cached_key(|entry| {
                std::cmp::Reverse(
                    fs::metadata(inbox.join(&entry.path))
                        .and_then(|meta| meta.modified())
                        .ok(),
                )
            });
            self.inbox = entries;
        }
    }

    fn inbox_directory(&self) -> Option<PathBuf> {
        if let Some(share) = &self.share {
            return Some(share.inbox.clone());
        }
        self.config.as_deref().and_then(Path::parent)
            .and_then(|path| path.join("Inbox").canonicalize().ok())
    }

    fn open_inbox_file(&mut self, path: &str) {
        if let Err(error) = self.inbox_file(path).and_then(|file| open_received(&file)) {
            self.problem(error);
        }
    }

    fn inbox_file(&self, path: &str) -> Result<PathBuf> {
        let inbox = self.inbox_directory().context("The inbox is unavailable")?;
        let file = server::resolve(&inbox, path).context("This received file is unavailable")?;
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
    {
        state.gallery_previews.start(waker.clone());
        if !cfg!(debug_assertions) && let Err(error) = crate::desktop_links::register() {
            eprintln!("Molo Share could not register Remote Control links: {error}");
        }
    }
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
    if let Some(result) = state.discovery_task.as_ref().map(mpsc::Receiver::try_recv)
        && !matches!(result, Err(mpsc::TryRecvError::Empty))
    {
        state.discovery_task = None;
        match result {
            Ok(Ok(DiscoveryResult::Sessions(sessions))) => state.sessions = Some(sessions),
            Ok(Ok(DiscoveryResult::Joined(link))) => {
                if let Err(error) = open::that(link) {
                    state.problem(format!("Could not open the share in your browser. {error}"));
                } else {
                    state.selected_session = None;
                }
            }
            Ok(Err(error)) => state.problem(error),
            Err(_) => state.problem("The network action ended. Try again."),
        }
        updated = true;
    }
    updated |= expire_gallery_letter(state);
    #[cfg(windows)]
    {
        if let Some(result) = state.camera_query.as_ref().map(mpsc::Receiver::try_recv)
            && !matches!(result, Err(mpsc::TryRecvError::Empty))
        {
            state.camera_query = None;
            state.cameras = Some(result.unwrap_or_else(|_| Err(anyhow::anyhow!("Could not list cameras."))));
            updated = true;
        }
        if let Some(scanner) = &mut state.scanner {
            match scanner.poll(state.waker.clone()) {
                Ok(true) => tx.wake_at_key(rune::WakeKey::new(5), now + 0.1),
                result => {
                    close_scanner(state, tx);
                    if let Err(error) = result {
                        state.problem(error);
                    }
                    updated = true;
                }
            }
        }
        if let Some(view) = &mut state.workspace_view {
            match view.poll(state.waker.clone()) {
                Ok(true) => tx.wake_at_key(rune::WakeKey::new(6), now + 0.1),
                result => {
                    close_workspace(state, tx);
                    if let Err(error) = result {
                        state.problem(error);
                    }
                    updated = true;
                }
            }
        }
        match state.scanned_remote.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(code)) => {
                close_scanner(state, tx);
                open_remote_viewer(state, &code);
                updated = true;
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => state.scanned_remote = None,
            _ => {}
        }
        updated |= state.gallery_previews.poll();
        if state.remote.as_ref().is_some_and(|session| session.ended()) {
            state.remote_diagnostics = state.remote.take().map(|session| session.diagnostics());
            updated = true;
        }
        if let Some(message) = state.remote_viewer.as_ref().and_then(|viewer| viewer.ended()) {
            state.remote_viewer = None;
            if !message.is_empty() {
                state.problem(message);
            }
            updated = true;
        }
        let connected = state.remote.as_ref().is_some_and(|session| session.connected());
        if state.remote_connected != connected {
            state.remote_connected = connected;
            updated = true;
        }
    }
    if let Some(result) = state.saving_shared.as_ref().map(mpsc::Receiver::try_recv) {
        match result {
            Ok(result) => {
                state.saving_shared = None;
                match result {
                    Ok(name) => {
                        state.refresh_inbox();
                        state.notice = Some((format!("Saved {name} to the inbox."), false));
                    }
                    Err(error) => state.problem(error),
                }
                updated = true;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                state.saving_shared = None;
                state.problem("The save stopped. Try saving the file again.");
                updated = true;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    if now >= state.next_activity {
        state.next_activity = now + 0.4;
        if let Some(share) = &state.share {
            let direct = share.host_direct_files();
            if direct != state.direct_files {
                if let Some(file) = direct.iter().find(|file| !state.direct_files.iter().any(|old| old.id == file.id)) {
                    state.direct_notice = Some(file.clone());
                } else if direct.is_empty() {
                    state.direct_notice = None;
                }
                state.direct_files = direct;
                updated = true;
            }
            let shared = share.shared_workspace_files();
            if shared != state.shared_files {
                state.shared_files = shared;
                updated = true;
            }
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
    if key.key == rune::Key::Escape && std::mem::take(&mut state.generate_menu) {
        return true;
    }
    #[cfg(windows)]
    if key.key == rune::Key::Escape && std::mem::take(&mut state.camera_picker) {
        return true;
    }
    #[cfg(windows)]
    if key.key == rune::Key::Escape && state.scanner.is_some() {
        close_scanner(state, tx);
        return true;
    }
    #[cfg(windows)]
    if key.key == rune::Key::Escape && state.workspace_view.is_some() {
        close_workspace(state, tx);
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

pub fn party_name(state: &State) -> Option<String> {
    let folder = state.share.as_ref()?.folder()?;
    let name = folder.file_name().and_then(|name| name.to_str()).unwrap_or("Party files");
    Some(if name == "Party files" { "Party created".into() } else { format!("Party · {name}") })
}

pub fn disconnect_party(state: &mut State, tx: &mut Tx) {
    match state.change_folder(None) {
        Ok(()) => {
            state.connected_devices.clear();
            state.shared_files.clear();
            state.direct_notice = None;
            state.direct_files.clear();
            if state.page == Page::PartyQr {
                state.page = Page::Connect;
                tx.instant();
                tx.scroll_to_instant("content-scroll", 0.0, 0.0);
            }
        }
        Err(error) => state.problem(error),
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
        Page::PartyQr => generate_subpage(pairing(state, workspace, true)),
        #[cfg(windows)]
        Page::RemoteQr => generate_subpage(remote_card(state)),
        Page::Offline => generate_subpage(offline(state, workspace.compact(), workspace.scale)),
        Page::Connect => connect(state, workspace),
        Page::Transfers => connect_subpage(inbox(state)),
        Page::Preferences => preferences(state),
    }
}

fn generate_subpage(content: El) -> El {
    col().w_full().gap(12.0)
        .child(qr_tabs(true, scan_qr, open_generate_qr))
        .child(content)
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
        Ok(session) => {
            if let Some(share) = &state.share {
                share.set_browser_remote(crate::desktop_remote::RemoteSession::browser_handler(Some(&session)));
            }
            state.notice = None;
            state.remote = Some(session);
        }
        Err(error) => state.problem(error),
    }
}

#[cfg(windows)]
fn open_remote_viewer(state: &mut State, code: &str) {
    let result = (|| {
        let pairing = crate::desktop_remote::viewer::Pairing::parse(code.trim())?;
        ensure!(state.remote.as_ref().is_none_or(|session| !pairing.matches(&session.code)),
            "Use a code from another PC.");
        let waker = state.waker.clone().context("Remote Control is still starting.")?;
        crate::desktop_remote::viewer::Viewer::open(pairing, waker)
    })();
    match result {
        Ok(viewer) => {
            state.remote_viewer = Some(viewer);
            state.notice = None;
        }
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
    match &state.remote {
        None => card
            .child(body("Let a nearby Windows or Android device control this PC."))
            .child(button("start-remote", "Create code", "qr", true, begin_remote)),
        Some(session) if state.remote_connected => {
            card.child(body(format!("{} connected", session.device_name())))
        }
        Some(session) => {
            let mut active = card
                .child(body("Scan the QR or open the link on the other device. Both expire in 3 minutes."))
                .child(playback::qr_view("remote-qr", &session.qr, 184.0, "One-time Remote Control pairing QR"));
            if let Some(link) = state.share.as_ref().and_then(Share::origin)
                .and_then(|origin| url::Url::parse(&origin).ok())
            {
                let mut link = link;
                link.set_path("/app/");
                link.set_query(Some("remote=1"));
                let code = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("code", &session.code).finish();
                link.set_fragment(Some(&code));
                let link = link.to_string();
                active = active.child(label("Remote Control link", 13.0, ink()))
                    .child(body(link.clone()))
                    .child(button("copy-remote-link", "Copy Remote Control link", "copy", false, move |state, tx| {
                        tx.copy(link.clone());
                        state.notice = Some(("Remote Control link copied.".into(), false));
                    }));
            }
            active.child(button("cancel-remote", "Cancel pairing", "stop", false, |state, _| state.remote = None))
        }
    }
}

fn connect(state: &State, workspace: Workspace) -> El {
    col()
        .w_full()
        .gap(12.0)
        .child(heading(
            "Connect",
            "Connect to devices on the same Wi-Fi or hotspot.",
        ))
        .child(qr_tabs(false, scan_qr, open_generate_qr))
        .child(pairing(state, workspace, false))
        .child(button("open-workspaces", "Workspaces", "wifi", false, open_workspace))
        .child(network_sessions(state))
}

#[cfg(windows)]
fn scan_qr(state: &mut State, tx: &mut Tx) {
    if state.scanner.is_some() {
        return;
    }
    state.camera_picker = true;
    tx.focus("scan-photo", false);
    if state.camera_query.is_some() {
        return;
    }
    let (send, receive) = mpsc::channel();
    let waker = state.waker.clone();
    state.cameras = None;
    state.camera_query = Some(receive);
    std::thread::spawn(move || {
        let _ = send.send(crate::desktop_web::webcams());
        if let Some(waker) = waker {
            waker();
        }
    });
}

#[cfg(not(windows))]
fn scan_qr(state: &mut State, _: &mut Tx) {
    launch_scanner(state, None, false);
}

fn launch_scanner(state: &mut State, camera: Option<&str>, photo_only: bool) {
    let Some(share) = &state.share else {
        state.problem("The local scanner is unavailable. Restart Molo Share and try again.");
        return;
    };
    #[cfg(windows)]
    let mut address = {
        if state.scanner.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        let waker = state.waker.clone();
        state.scanned_remote = Some(receive);
        share.open_desktop_scanner(move |code| {
            if send.send(code).is_ok() && let Some(waker) = waker {
                waker();
            }
        })
    };
    #[cfg(not(windows))]
    let mut address = format!("http://127.0.0.1:{}/app/?scan=1#", share.port);
    #[cfg(windows)]
    address.push_str(if state.dark_mode { "&theme=dark" } else { "&theme=light" });
    if photo_only {
        address.push_str("&photo=1");
    } else if let Some(camera) = camera {
        address.push_str("&camera=");
        address.extend(url::form_urlencoded::byte_serialize(camera.as_bytes()));
    }
    #[cfg(windows)]
    {
        match web_data(state) {
            Ok(data) => {
                state.notice = None;
                state.scanner = Some(crate::desktop_web::EmbeddedPage::new(address, data));
            }
            Err(error) => {
                share.close_desktop_scanner();
                state.scanned_remote = None;
                state.problem(error);
            }
        }
    }
    #[cfg(not(windows))]
    if let Err(error) = open_web_window(state, address) {
        state.problem(format!("Could not open the camera. {error}"));
    }
}

#[cfg(windows)]
fn close_scanner(state: &mut State, tx: &mut Tx) {
    state.scanner = None;
    state.scanned_remote = None;
    if let Some(share) = &state.share {
        share.close_desktop_scanner();
    }
    tx.focus("scan-qr", false);
}

#[cfg(windows)]
pub fn scanner_view(state: &State, [top, right, bottom, left]: [f32; 4]) -> Option<El> {
    let scanner = state.scanner.as_ref()?;
    Some(col().key("desktop-scanner").w_full().h_full().fill(paper())
        .pt(top).pr(right).pb(bottom).pl(left)
        .child(row().w_full().h(56.0).center_y().px(14.0).gap(12.0).fill(surface())
            .child(button("scanner-back", "Back", "", false, close_scanner).w(84.0))
            .child(label("Scan QR", 18.0, ink())))
        .child(col().key("scanner-webview").w_full().grow(1.0).min_h(0.0).center()
            .native_view(&scanner.slot)
            .child(body("Opening scanner…"))))
}

#[cfg(windows)]
pub fn camera_menu(state: &State, view: El) -> El {
    if !state.camera_picker {
        return view;
    }
    let mut menu = panel().key("webcam-picker").role("menu")
        .anchored_fit("scan-qr", rune::Side::Bottom, rune::Align::Start, 6.0)
        .modal(true, |state: &mut State| state.camera_picker = false)
        .w(300.0).padding(10.0).gap(6.0).fill(surface()).border(1.0, outline())
        .child(label("Choose a webcam", 16.0, ink()));
    match &state.cameras {
        Some(Ok(cameras)) if !cameras.is_empty() => {
            for (index, camera) in cameras.iter().cloned().enumerate() {
                menu = menu.child(bounded_menu_button(format!("webcam-{index}"), camera.clone(), "video", move |state, _| {
                    state.camera_picker = false;
                    launch_scanner(state, Some(&camera), false);
                }));
            }
        }
        Some(Ok(_)) => menu = menu.child(body("No webcams found.")),
        Some(Err(error)) => menu = menu.child(body(error.to_string())),
        None => menu = menu.child(body("Finding webcams…")),
    }
    view.child(menu.child(bounded_menu_button("scan-photo", "Scan from a photo", "photo", |state, _| {
        state.camera_picker = false;
        launch_scanner(state, None, true);
    })))
}

fn open_workspace(state: &mut State, _: &mut Tx) {
    if let Err(error) = show_workspace(state, None) {
        state.problem(error);
    }
}

pub fn open_direct_notice(state: &mut State, _: &mut Tx) {
    let Some(file) = state.direct_notice.as_ref().map(|file| file.id.clone()) else {
        return;
    };
    match show_workspace(state, Some(&file)) {
        Ok(()) => state.direct_notice = None,
        Err(error) => state.problem(error),
    }
}

pub fn direct_notice_text(state: &State) -> Option<String> {
    let file = state.direct_notice.as_ref()?;
    Some(format!("{} sent you {}", file.sender, file.name))
}

pub fn dismiss_direct_notice(state: &mut State, _: &mut Tx) {
    state.direct_notice = None;
}

fn show_workspace(state: &mut State, file: Option<&str>) -> Result<()> {
    let address = state.share.as_ref().and_then(Share::host_workspace_url)
        .context("Start a sharing party to open its workspaces.")?;
    let mut address = url::Url::parse(&address)?;
    let mut fragment = address.fragment().unwrap_or_default().to_owned();
    if let Some(file) = file {
        fragment.push_str("&direct-file=");
        fragment.extend(url::form_urlencoded::byte_serialize(file.as_bytes()));
    }
    #[cfg(windows)]
    {
        address.query_pairs_mut().append_pair("embedded", "1");
        fragment.push_str(if state.dark_mode { "&theme=dark" } else { "&theme=light" });
        address.set_fragment(Some(&fragment));
        state.workspace_view = Some(crate::desktop_web::EmbeddedPage::new(address.into(), web_data(state)?));
        Ok(())
    }
    #[cfg(not(windows))]
    {
        address.set_fragment(Some(&fragment));
        open_web_window(state, address.into())
    }
}

#[cfg(windows)]
fn close_workspace(state: &mut State, tx: &mut Tx) {
    state.workspace_view = None;
    tx.focus("open-workspaces", false);
}

#[cfg(windows)]
pub fn workspace_view(state: &State, [top, right, bottom, left]: [f32; 4]) -> Option<El> {
    let workspace = state.workspace_view.as_ref()?;
    Some(col().key("desktop-workspace").w_full().h_full().fill(paper())
        .pt(top).pr(right).pb(bottom).pl(left)
        .child(row().w_full().h(56.0).center_y().px(14.0).gap(12.0).fill(surface())
            .child(button("workspace-back", "Back", "back", false, close_workspace))
            .child(label("Workspaces", 18.0, ink())))
        .child(col().key("workspace-webview").w_full().grow(1.0).min_h(0.0).center()
            .native_view(&workspace.slot)
            .child(body("Opening Workspaces…"))))
}

#[cfg(windows)]
fn web_data(state: &State) -> Result<PathBuf> {
    Ok(state.config.as_deref().and_then(Path::parent)
        .context("Molo Share application data is unavailable")?.join("WebView"))
}

#[cfg(not(windows))]
fn open_web_window(_: &mut State, address: String) -> Result<()> {
    Ok(open::that(address)?)
}

fn network_sessions(state: &State) -> El {
    let mut card = panel().child(label("Join a nearby party", 18.0, ink()));
    if state.discovery_task.is_some() {
        return card.child(body(if state.selected_session.is_some() {
            "Connecting…"
        } else {
            "Scanning the local network…"
        }));
    }
    card = card.child(button("scan-network", "Scan network", "scan", true, |state, _| {
        state.sessions = None;
        state.selected_session = None;
        state.share_password = TextEdit::new("").secure();
        state.discover(|| discovery::scan().map(DiscoveryResult::Sessions));
    }));
    if let Some(session) = &state.selected_session {
        let session = session.clone();
        return card
            .child(body(format!("{} · {}", session.name, session.address)))
            .child(
                text_input(&state.share_password, TextStyle::new(14.0, 400.0))
                    .key("share-password")
                    .single_line()
                    .w_full()
                    .padding(9.0)
                    .radius(11.0)
                    .fill(paper())
                    .color(ink())
                    .placeholder("Code shown on the sharing device", muted())
                    .label("Join code")
                    .on_edit(|state: &mut State| &mut state.share_password),
            )
            .child(row().w_full().gap(6.0).flex_wrap()
                .child(button("join-share", "Join party", "folder", true, move |state, _| {
                    let password = state.share_password.text.trim().to_owned();
                    let short = password.len() == 8 && password.bytes()
                        .all(|byte| matches!(byte.to_ascii_uppercase(), b'2'..=b'9' | b'A'..=b'H' | b'J'..=b'N' | b'P'..=b'Z'));
                    let legacy = password.len() == 12 && password.bytes().all(|byte| byte.is_ascii_hexdigit());
                    if !short && !legacy {
                        state.problem("Enter the join code shown on the sharing device.");
                        return;
                    }
                    state.share_password = TextEdit::new("").secure();
                    let address = session.address;
                    state.discover(move || join_share(address, &password).map(DiscoveryResult::Joined));
                }))
                .child(button("cancel-join", "Back to results", "back", false, |state, _| {
                    state.selected_session = None;
                    state.share_password = TextEdit::new("").secure();
                    state.notice = None;
                })));
    }
    if let Some(sessions) = &state.sessions {
        if sessions.is_empty() {
            card = card.child(body("No parties found. Ask the host to start sharing, then scan again."));
        }
        for session in sessions {
            let session = session.clone();
            card = card.child(button(
                format!("join-{}", session.address),
                format!("{} · {}", session.name, session.address),
                "folder",
                false,
                move |state, tx| {
                    state.selected_session = Some(session.clone());
                    state.notice = None;
                    tx.focus("share-password", true);
                },
            ));
        }
    }
    card
}

fn join_share(address: std::net::SocketAddrV4, password: &str) -> Result<String> {
    let origin = format!("http://{address}");
    let agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .new_agent();
    let mut response = match agent
        .post(format!("{origin}/discovery/join"))
        .header("Content-Type", "application/octet-stream")
        .send(password.as_bytes())
    {
        Ok(response) if response.status().as_u16() == 200 => response,
        Err(ureq::Error::StatusCode(403)) => anyhow::bail!("Incorrect join code."),
        _ => anyhow::bail!("Could not open this share. Check that sharing is on and scan again."),
    };
    let path = response.body_mut().with_config().limit(64).read_to_string()?;
    let link = format!("{origin}{path}");
    ensure!(path.starts_with("/s/") && local_link(&link).is_some(), "The device returned an invalid share link.");
    Ok(link)
}

#[cfg(test)]
fn upload_address(value: &str) -> Option<String> {
    let value = value.trim();
    let with_scheme;
    let value = if value.contains("://") {
        value
    } else {
        with_scheme = format!("http://{value}");
        &with_scheme
    };
    let mut url = molo_share_core::local_inbox_link(value).or_else(|| local_link(value))?;
    let path = format!("{}/upload", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Some(url.into())
}

#[cfg(test)]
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
                .child(label("Transfers", 27.0, ink()))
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
                            .inbox_directory()
                            .context("The inbox is unavailable")
                            .and_then(|inbox| open::that(inbox).map_err(Into::into));
                        if let Err(error) = result {
                            state.problem(error);
                        }
                    },
                )),
        )
        .child(shared_files_panel(state))
        .child(label("Saved and received", 18.0, ink()))
        .child(list)
}

fn shared_files_panel(state: &State) -> El {
    let mut panel = panel().padding(10.0).gap(6.0).child(label("Shared in the party", 18.0, ink()));
    if state.shared_files.is_empty() {
        panel = panel.child(body("Files shared with everyone appear here."));
    }
    for file in &state.shared_files {
        panel = panel.child(shared_file_row("transfers", file));
    }
    panel
}

fn shared_file_row(prefix: &str, file: &SharedFile) -> El {
    let id = file.id.clone();
    row().w_full().gap(6.0).center_y().key(format!("{prefix}-shared-{id}"))
        .child(col().w(0.0).grow(1.0).min_w(0.0)
            .child(label(&file.name, 13.0, ink()).truncate())
            .child(label(format!("{} · {}", file.sender, data_amount(file.bytes)), 11.0, muted()).truncate()))
        .child(icon_button(format!("{prefix}-save-shared-{id}"), format!("Save {}", file.name), "download", move |state, _| {
            if state.saving_shared.is_some() {
                state.problem("A shared file is already being saved.");
                return;
            }
            if let Some(share) = state.share.clone() {
                let id = id.clone();
                let waker = state.waker.clone();
                let (send, receive) = mpsc::channel();
                state.saving_shared = Some(receive);
                std::thread::spawn(move || {
                    let _ = send.send(share.save_shared_workspace_file(&id));
                    if let Some(waker) = waker {
                        waker();
                    }
                });
            }
        }))
}

fn show_transfers(state: &mut State, tx: &mut Tx) {
    state.refresh_inbox();
    state.page = Page::Transfers;
    tx.scroll_to_instant("content-scroll", 0.0, 0.0);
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
                icon_button("activity-inbox", "Show transfers", "inbox", show_transfers)
                .size(34.0, 34.0),
            ),
    );
    let active = state.activity.iter().filter(|item| !item.complete);
    for item in active.take(if compact { 1 } else { 3 }) {
        card = card.child(transfer_progress(item));
    }
    for file in state.shared_files.iter().take(if compact { 1 } else { 3 }) {
        card = card.child(shared_file_row("activity", file));
    }
    for entry in state.inbox.iter().take(if compact { 1 } else { 4 }) {
        card = card.child(received_row("recent", entry));
    }
    if state.inbox.is_empty() && state.activity.is_empty() && state.shared_files.is_empty() {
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

fn start_party(state: &mut State, _: &mut Tx) {
    let result = (|| {
        let data = state.config.as_deref().and_then(Path::parent)
            .context("Molo Share application data is unavailable")?;
        let folder = data.join("Party files");
        fs::create_dir_all(&folder)?;
        state.change_folder(Some(&folder))
    })();
    if let Err(error) = result {
        state.problem(error);
    }
}

fn pairing(state: &State, workspace: Workspace, show_qr: bool) -> El {
    let card = panel().fill(accent_surface());
    let Some(folder) = state.share.as_ref().and_then(Share::folder) else {
        return card
            .child(label("Start a sharing party", 24.0, ink()).wrap())
            .child(body("Start a party so nearby devices can join and exchange files."))
            .child(row().w_full().child(button(
                "start-party", "Start party", "wifi", true, start_party,
            )));
    };
    let name = folder.file_name().and_then(|name| name.to_str()).unwrap_or("Shared folder");
    let mut details = col().w_full().min_w(0.0).gap(10.0)
        .child(label(if show_qr { "Party invite" } else { "Your sharing party" }, 24.0, ink()).wrap())
        .child(body(format!("Sharing {name}")))
        .child(party_graph(&state.connected_devices));
    let mut actions = row().w_full().gap(6.0).flex_wrap();
    if let Some(qr) = &state.pairing {
        if let Some(link) = &state.link {
            let manual = state.share.as_ref().and_then(Share::discovery_password)
                .and_then(|password| molo_share_core::manual_invite(link, &password));
            let address = if let Some(manual) = &manual {
                details = details.child(body(format!("Join code · {}", manual.path().trim_start_matches("/j/"))));
                manual.as_str()
            } else {
                link
            };
            details = details.child(label("Type in browser", 13.0, ink()))
                .child(body(address.strip_prefix("http://").unwrap_or(address)));
        }
        actions = actions.child(button(
            "copy-link", "Copy invite link", "copy", true, |state, tx| {
                if let Some(link) = &state.link {
                    tx.copy(link.clone());
                    state.notice = Some(("Invite link copied.".into(), false));
                }
            },
        ));
        let details = details.child(actions.child(end_party_button()));
        if !show_qr {
            return card.child(details);
        }
        let invite = playback::qr_view("pairing-code", qr, 176.0, "Party invite QR code");
        return if workspace.compact() {
            card.child(details).child(row().w_full().justify_center().child(invite))
        } else {
            card.child(row().w_full().gap(18.0).center_y().child(details.w(0.0).grow(1.0)).child(invite))
        };
    }
    card.child(details.child(body("Connect this PC to your local network to invite people."))
        .child(actions.child(button("refresh-invite", "Refresh invite", "refresh", true, |state, _| {
            if let Err(error) = state.refresh_link() {
                state.problem(error);
            } else if state.link.is_none() {
                state.problem("No local network address is available yet.");
            } else {
                state.notice = None;
            }
        })).child(end_party_button())))
}

fn end_party_button() -> El {
    button("end-party", "End party", "stop", false, disconnect_party)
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
            .child(button("files-transfers", "Shared and received files", "inbox", false, show_transfers))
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
        .child(button("files-transfers", "Shared and received files", "inbox", false, show_transfers))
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
                "Choose a file and select Scan QR on the receiving device.",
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
