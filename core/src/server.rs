use crate::{
    Entry, Transfer,
    optical::{Broadcast, Frame},
};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Path as Route, Query, State as AxumState},
    http::{HeaderMap, HeaderValue, Request, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::io::AsyncWriteExt;
use tower::ServiceExt;
use tower_http::services::ServeFile;
use uuid::Uuid;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

#[path = "workspace.rs"]
mod workspace;
pub use workspace::SharedFile;
#[cfg(windows)]
#[path = "browser_remote.rs"]
mod browser_remote;
#[cfg(windows)]
pub use browser_remote::{BrowserRemoteAccess, BrowserRemoteChannel, BrowserRemoteHandler};

type Api<T> = std::result::Result<T, (StatusCode, &'static str)>;
pub type ThumbnailProvider = fn(&Path, Option<u64>) -> Option<(&'static str, Vec<u8>)>;

#[cfg(windows)]
struct DesktopScan {
    token: Uuid,
    opened: Instant,
    accept: Box<dyn FnOnce(String) + Send>,
}

#[derive(Default)]
struct Library {
    root: Option<PathBuf>,
    token: Uuid,
    discoverable: bool,
    discovery_password: Option<String>,
    revision: u64,
    broadcast: Option<Arc<Broadcast>>,
    devices: HashMap<Uuid, DevicePresence>,
    workspace: workspace::Party,
}

struct DevicePresence {
    name: String,
    seen: Instant,
}

const DEVICE_TIMEOUT: Duration = Duration::from_secs(10);

pub fn device_label(value: &str) -> Option<String> {
    let name: String = value
        .chars()
        .filter(|ch| !ch.is_control())
        .take(64)
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[derive(Clone)]
pub struct Share {
    library: Arc<RwLock<Library>>,
    pub inbox: PathBuf,
    pub port: u16,
    staging: PathBuf,
    inbox_token: Uuid,
    transfers: Arc<Mutex<Vec<Transfer>>>,
    thumbnail_provider: Option<ThumbnailProvider>,
    thumbnail_slots: Arc<tokio::sync::Semaphore>,
    archive_slots: Arc<tokio::sync::Semaphore>,
    #[cfg(windows)]
    desktop_scan: Arc<Mutex<Option<DesktopScan>>>,
    #[cfg(windows)]
    browser_remote: Arc<RwLock<Option<BrowserRemoteHandler>>>,
    #[cfg(windows)]
    browser_remote_slot: Arc<tokio::sync::Semaphore>,
}

impl Share {
    pub fn start(inbox: PathBuf, port: u16) -> Result<Self> {
        Self::start_with_thumbnails(inbox, port, None)
    }

    pub fn start_with_thumbnails(
        inbox: PathBuf,
        port: u16,
        thumbnail_provider: Option<ThumbnailProvider>,
    ) -> Result<Self> {
        fs::create_dir_all(&inbox)?;
        let inbox = inbox.canonicalize()?;
        let staging = inbox
            .parent()
            .unwrap_or(&inbox)
            .join(".molo-upload-staging");
        fs::create_dir_all(&staging)?;
        let staging = staging.canonicalize()?;
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let share = Self {
            library: Arc::default(),
            inbox,
            port,
            staging,
            inbox_token: Uuid::new_v4(),
            transfers: Arc::default(),
            thumbnail_provider,
            thumbnail_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            archive_slots: Arc::new(tokio::sync::Semaphore::new(4)),
            #[cfg(windows)]
            desktop_scan: Arc::default(),
            #[cfg(windows)]
            browser_remote: Arc::default(),
            #[cfg(windows)]
            browser_remote_slot: Arc::new(tokio::sync::Semaphore::new(1)),
        };
        let routes = share
            .clone()
            .router()
            .layer(middleware::from_fn(local_peer));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("molo-lan".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let result = match tokio::net::TcpListener::from_std(listener) {
                        Ok(listener) => {
                            axum::serve(
                                listener,
                                routes.into_make_service_with_connect_info::<SocketAddr>(),
                            )
                            .await
                        }
                        Err(error) => Err(error),
                    };
                    if let Err(error) = result {
                        eprintln!("Molo Share server stopped: {error}");
                    }
                });
            })?;
        Ok(share)
    }

    pub fn enable_discovery(&self, name: &'static str) -> Result<()> {
        crate::discovery::serve(self.clone(), name)?;
        let mut library = self.library.write().unwrap();
        library.discoverable = true;
        if library.root.is_some() {
            library.discovery_password = Some(new_discovery_password());
        }
        Ok(())
    }

    pub fn discovery_password(&self) -> Option<String> {
        self.library.read().unwrap().discovery_password.clone()
    }

    pub(crate) fn is_discoverable(&self) -> bool {
        self.library.read().unwrap().discovery_password.is_some()
    }

    pub fn folder(&self) -> Option<PathBuf> {
        self.library.read().unwrap().root.clone()
    }

    pub fn set_folder(&self, folder: Option<&Path>) -> Result<()> {
        let folder = folder.map(Path::canonicalize).transpose()?;
        if let Some(folder) = &folder {
            ensure!(folder.is_dir(), "Choose a directory");
            ensure!(
                !folder.starts_with(&self.inbox)
                    && !self.inbox.starts_with(folder)
                    && !folder.starts_with(&self.staging)
                    && !self.staging.starts_with(folder),
                "Choose a folder outside the Molo Share inbox and its parent directories"
            );
        }
        let mut library = self.library.write().unwrap();
        if library.root != folder {
            if library.root.is_none() || folder.is_none() {
                library.token = Uuid::new_v4();
                library.discovery_password =
                    (library.discoverable && folder.is_some()).then(new_discovery_password);
                library.devices.clear();
                library.workspace = workspace::Party::default();
            }
            library.root = folder;
            library.revision += 1;
        }
        Ok(())
    }

    pub fn link(&self) -> Option<String> {
        self.link_at(None)
    }

    pub fn link_at(&self, address: Option<Ipv4Addr>) -> Option<String> {
        let library = self.library.read().unwrap();
        library.root.as_ref()?;
        Some(format!(
            "{}/p/{}",
            self.origin_at(address)?,
            crate::token_alias(library.token)
        ))
    }

    pub fn origin(&self) -> Option<String> {
        self.origin_at(None)
    }

    pub fn inbox_link(&self) -> Option<String> {
        Some(format!(
            "{}/r/{}/",
            self.origin()?,
            self.inbox_token.simple()
        ))
    }

    pub fn short_inbox_link(&self) -> Option<String> {
        Some(format!("{}/i/{}", self.origin()?, crate::token_alias(self.inbox_token)))
    }

    pub fn host_workspace_url(&self) -> Option<String> {
        let library = self.library.read().unwrap();
        library.root.as_ref()?;
        Some(format!(
            "http://127.0.0.1:{}/s/{}/?workspace=1#owner={}",
            self.port, library.token.simple(), library.workspace.owner
        ))
    }

    pub fn origin_at(&self, address: Option<Ipv4Addr>) -> Option<String> {
        if let Some(ip) = address.and_then(|ip| private_ipv4(ip.into())) {
            return Some(format!("http://{ip}:{}", self.port));
        }
        #[cfg(target_os = "android")]
        {
            // Android callers supply the address from ConnectivityManager.
            None
        }
        #[cfg(not(target_os = "android"))]
        self.desktop_origin()
    }

    #[cfg(not(target_os = "android"))]
    fn desktop_origin(&self) -> Option<String> {
        // UDP connect selects the route locally without sending traffic.
        let route = std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|socket| {
                socket.connect("192.0.2.1:9")?;
                socket.local_addr()
            })
            .ok()
            .and_then(|address| private_ipv4(address.ip()));
        let ip = route.or_else(|| {
            if_addrs::get_if_addrs()
                .ok()?
                .into_iter()
                .filter_map(|interface| private_ipv4(interface.ip()))
                .min_by_key(Ipv4Addr::is_link_local)
        })?;
        Some(format!("http://{ip}:{}", self.port))
    }

    pub fn set_broadcast(&self, broadcast: Option<Arc<Broadcast>>) {
        self.library.write().unwrap().broadcast = broadcast;
    }

    pub fn transfers(&self) -> Vec<Transfer> {
        self.transfers.lock().unwrap().clone()
    }

    pub fn connected_devices(&self) -> Vec<String> {
        let mut library = self.library.write().unwrap();
        library
            .devices
            .retain(|_, device| device.seen.elapsed() < DEVICE_TIMEOUT);
        let mut names: Vec<_> = library
            .devices
            .values()
            .map(|device| device.name.clone())
            .collect();
        names.sort();
        names
    }

    #[cfg(windows)]
    pub fn open_desktop_scanner(&self, accept: impl FnOnce(String) + Send + 'static) -> String {
        let token = Uuid::new_v4();
        *self.desktop_scan.lock().unwrap() = Some(DesktopScan {
            token,
            opened: Instant::now(),
            accept: Box::new(accept),
        });
        format!("http://127.0.0.1:{}/app/?scan=1#desktop={token}", self.port)
    }

    #[cfg(windows)]
    pub fn close_desktop_scanner(&self) {
        self.desktop_scan.lock().unwrap().take();
    }

    #[cfg(windows)]
    pub fn set_browser_remote(&self, handler: BrowserRemoteHandler) {
        *self.browser_remote.write().unwrap() = Some(handler);
    }

    pub fn router(self) -> Router {
        let routes = Router::new()
            .route("/app/", get(web_app))
            .route("/app/{asset}", get(web_asset))
            .route("/discovery/join", post(join_discovered))
            .route("/j/{code}", get(web_manual_invite))
            .route("/j/{code}/", get(web_manual_invite))
            .route("/p/{alias}", get(web_party_alias))
            .route("/p/{alias}/", get(web_party_alias))
            .route("/s/{token}/", get(web))
            .route("/s/{token}/files", get(files))
            .route("/s/{token}/library", get(library_info))
            .route("/s/{token}/file", get(file))
            .route("/s/{token}/thumbnail", get(thumbnail))
            .route("/s/{token}/upload", post(upload))
            .route("/r/{token}/", get(web_inbox))
            .route("/r/{token}/upload", post(upload_to_inbox))
            .route("/i/{alias}", get(web_inbox_alias))
            .route("/i/{alias}/", get(web_inbox_alias))
            .route("/s/{token}/start", post(start_broadcast))
            .route("/s/{token}/repair", post(repair));
        #[cfg(windows)]
        let routes = routes
            .route("/app/desktop-scan", post(accept_desktop_scan))
            .route("/app/browser-remote", get(browser_remote::upgrade));
        let routes = routes.merge(workspace::routes());
        routes.with_state(self)
    }

    fn root(&self, token: &str) -> Api<PathBuf> {
        self.library_snapshot(token, None).map(|(root, _)| root)
    }

    fn library_snapshot(&self, token: &str, revision: Option<u64>) -> Api<(PathBuf, u64)> {
        let library = self.library.read().unwrap();
        if !matches!(Uuid::parse_str(token), Ok(id) if id == library.token) {
            return Err((StatusCode::NOT_FOUND, "Share unavailable"));
        }
        if revision.is_some_and(|revision| revision != library.revision) {
            return Err((StatusCode::CONFLICT, "The shared folder changed"));
        }
        let root = library
            .root
            .clone()
            .ok_or((StatusCode::NOT_FOUND, "Share unavailable"))?;
        Ok((root, library.revision))
    }
}

#[cfg(windows)]
async fn accept_desktop_scan(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    AxumState(share): AxumState<Share>,
    headers: HeaderMap,
    request: Request<Body>,
) -> Api<StatusCode> {
    let host = format!("127.0.0.1:{}", share.port);
    let origin = format!("http://{host}");
    let get = |key| headers.get(key).and_then(|value| value.to_str().ok());
    if !peer.ip().is_loopback()
        || get("host") != Some(host.as_str())
        || get("origin") != Some(origin.as_str())
    {
        return Err((StatusCode::FORBIDDEN, "Open Scan QR in Molo Share on this PC."));
    }
    let token = get("x-molo-scan").and_then(|value| Uuid::parse_str(value).ok());
    let body = axum::body::to_bytes(request.into_body(), 4_096)
        .await
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid Remote Control code."))?;
    let code: String = serde_json::from_slice(&body)
        .ok()
        .filter(|code: &String| code.starts_with("MOLODESK:") && code.len() <= 2_400)
        .ok_or((StatusCode::BAD_REQUEST, "Invalid Remote Control code."))?;
    let scan = {
        let mut pending = share.desktop_scan.lock().unwrap();
        if !pending.as_ref().is_some_and(|scan| {
            token == Some(scan.token) && scan.opened.elapsed() < Duration::from_secs(600)
        }) {
            return Err((StatusCode::GONE, "Open Scan QR in Molo Share again."));
        }
        pending.take().unwrap()
    };
    (scan.accept)(code);
    Ok(StatusCode::NO_CONTENT)
}

fn new_discovery_password() -> String {
    Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase()
}

fn check_discovery_code(library: &Library, code: &[u8]) -> Api<()> {
    let expected = library
        .discovery_password
        .as_ref()
        .ok_or((StatusCode::NOT_FOUND, "Share unavailable"))?;
    let valid = if code.len() == 8 {
        crate::discovery_code(expected).is_some_and(|expected| {
            bool::from(code.to_ascii_uppercase().ct_eq(expected.as_bytes()))
        })
    } else {
        bool::from(code.to_ascii_uppercase().ct_eq(expected.as_bytes()))
    };
    if !valid {
        return Err((StatusCode::FORBIDDEN, "Incorrect join code"));
    }
    Ok(())
}

async fn join_discovered(
    AxumState(share): AxumState<Share>,
    request: Request<Body>,
) -> Api<impl IntoResponse> {
    if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        != Some("application/octet-stream")
    {
        return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "Send a share password"));
    }
    let password = tokio::time::timeout(
        Duration::from_secs(3),
        axum::body::to_bytes(request.into_body(), 12),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or((StatusCode::BAD_REQUEST, "Invalid share password"))?;
    let library = share.library.read().unwrap();
    check_discovery_code(&library, &password)?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        format!("/s/{}/", library.token.simple()),
    ))
}

#[derive(Serialize)]
struct LibraryInfo {
    revision: u64,
    name: String,
    guest_devices: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    directory: Option<DirectoryStatus>,
}

#[derive(Serialize)]
struct DirectoryStatus {
    stamp: Option<String>,
}

#[derive(Deserialize)]
struct LibraryQuery {
    path: Option<String>,
}

fn folder_name(root: &Path) -> String {
    root.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Shared folder")
        .into()
}

async fn library_info(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    Query(query): Query<LibraryQuery>,
    headers: HeaderMap,
) -> Api<impl IntoResponse> {
    let (root, revision, guest_devices) = {
        let mut library = share.library.write().unwrap();
        if Uuid::parse_str(&token) != Ok(library.token) {
            return Err((StatusCode::NOT_FOUND, "Share unavailable"));
        }
        let root = library
            .root
            .clone()
            .ok_or((StatusCode::NOT_FOUND, "Share unavailable"))?;
        library
            .devices
            .retain(|_, device| device.seen.elapsed() < DEVICE_TIMEOUT);
        if let Some(id) = headers
            .get("x-molo-device")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| Uuid::parse_str(value).ok())
        {
            if library.devices.len() < 64 || library.devices.contains_key(&id) {
                let name = headers
                    .get("x-molo-device-name")
                    .and_then(|value| value.to_str().ok())
                    .and_then(device_label)
                    .unwrap_or_else(|| "Nearby device".into());
                library.devices.insert(
                    id,
                    DevicePresence {
                        name,
                        seen: Instant::now(),
                    },
                );
            }
        }
        (root, library.revision, library.devices.len())
    };
    let name = folder_name(&root);
    let directory = if let Some(path) = query.path {
        let stamp = tokio::task::spawn_blocking(move || {
            read_directory(&root, &path).map(|items| directory_stamp(&items))
        })
        .await
        .map_err(internal)?;
        Some(DirectoryStatus { stamp: stamp.ok() })
    } else {
        None
    };
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(LibraryInfo {
            revision,
            name,
            guest_devices,
            directory,
        }),
    ))
}

fn private_ipv4(address: IpAddr) -> Option<Ipv4Addr> {
    match address {
        IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() => Some(ip),
        _ => None,
    }
}

async fn local_peer(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if matches!(peer.ip(), IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() || ip.is_loopback())
    {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    }
}

pub fn resolve(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let mut path = root.to_path_buf();
    if !relative.is_empty() {
        for component in relative.split('/') {
            if component.is_empty()
                || component.contains(['\\', ':'])
                || !matches!(
                    Path::new(component).components().next(),
                    Some(Component::Normal(_))
                )
            {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "Invalid path"));
            }
            path.push(component);
            let metadata = path.symlink_metadata()?;
            if is_link(&metadata) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Links cannot be shared",
                ));
            }
        }
    }
    let canonical = path.canonicalize()?;
    if canonical.starts_with(root) {
        Ok(canonical)
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Outside the shared folder",
        ))
    }
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

fn read_directory(root: &Path, relative: &str) -> io::Result<Vec<(String, fs::Metadata)>> {
    let mut items = Vec::new();
    for item in fs::read_dir(resolve(root, relative)?)? {
        let item = item?;
        let metadata = match item.path().symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if is_link(&metadata) || !(metadata.is_dir() || metadata.is_file()) {
            continue;
        }
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        items.push((name, metadata));
    }
    items.sort_by_cached_key(|(name, metadata)| {
        (!metadata.is_dir(), name.to_lowercase(), name.clone())
    });
    Ok(items)
}

fn directory_stamp(items: &[(String, fs::Metadata)]) -> String {
    let mut stamp = DefaultHasher::new();
    for (name, metadata) in items {
        name.hash(&mut stamp);
        metadata.is_dir().hash(&mut stamp);
        metadata.len().hash(&mut stamp);
        metadata.modified().ok().hash(&mut stamp);
    }
    format!("{:016x}", stamp.finish())
}

fn directory_entries(items: Vec<(String, fs::Metadata)>, relative: &str) -> Vec<Entry> {
    items
        .into_iter()
        .map(|(name, metadata)| {
            let path = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            Entry {
                path,
                directory: metadata.is_dir(),
                video: metadata.is_file()
                    && mime_guess::from_path(&name)
                        .first_raw()
                        .is_some_and(|m| m.starts_with("video/")),
                image: metadata.is_file() && crate::is_image(&name),
                bytes: metadata.len(),
                name,
            }
        })
        .collect()
}

pub fn list(root: &Path, relative: &str) -> io::Result<Vec<Entry>> {
    Ok(directory_entries(read_directory(root, relative)?, relative))
}

#[derive(Default, Deserialize)]
struct FileQuery {
    #[serde(default)]
    path: String,
    #[serde(default)]
    download: bool,
    revision: Option<u64>,
}

async fn web(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
) -> Api<impl IntoResponse> {
    share.root(&token)?;
    Ok(web_app().await)
}

async fn web_inbox(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
) -> Api<impl IntoResponse> {
    if !matches!(Uuid::parse_str(&token), Ok(id) if id == share.inbox_token) {
        return Err((StatusCode::NOT_FOUND, "Inbox unavailable"));
    }
    Ok(web_app().await)
}

async fn web_party_alias(
    AxumState(share): AxumState<Share>,
    Route(alias): Route<String>,
) -> Api<impl IntoResponse> {
    let token = crate::token_from_alias(&alias)
        .ok_or((StatusCode::NOT_FOUND, "Share unavailable"))?
        .simple()
        .to_string();
    share.root(&token)?;
    Ok(alias_redirect(&format!("/s/{token}/")))
}

async fn web_manual_invite(
    AxumState(share): AxumState<Share>,
    Route(code): Route<String>,
) -> Api<Response> {
    let library = share.library.read().unwrap();
    let unavailable = (StatusCode::NOT_FOUND, "Party invite unavailable");
    if code.len() != 8 {
        return Err(unavailable);
    }
    check_discovery_code(&library, code.as_bytes()).map_err(|_| unavailable)?;
    Ok(alias_redirect(&format!("/s/{}/", library.token.simple())))
}

async fn web_inbox_alias(
    AxumState(share): AxumState<Share>,
    Route(alias): Route<String>,
) -> Api<impl IntoResponse> {
    if crate::token_from_alias(&alias) != Some(share.inbox_token) {
        return Err((StatusCode::NOT_FOUND, "Inbox unavailable"));
    }
    Ok(alias_redirect(&format!("/r/{}/", share.inbox_token.simple())))
}

fn alias_redirect(path: &str) -> Response {
    (
        [(header::CACHE_CONTROL, "no-store"), (header::REFERRER_POLICY, "no-referrer")],
        Redirect::temporary(path),
    ).into_response()
}

async fn web_app() -> impl IntoResponse {
    (
        [
            (header::REFERRER_POLICY, "no-referrer"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Html(include_str!("browser.html")),
    )
}

async fn web_asset(Route(asset): Route<String>) -> Api<impl IntoResponse> {
    let (kind, body): (&str, &[u8]) = match asset.as_str() {
        "app.css" | "app-0222.css" | "app-0223.css" | "app-0225.css" | "app-0226.css" | "app-0227.css" | "app-0229.css" | "app-0230.css" | "app-0233.css" => ("text/css", include_bytes!("pwa/app.css")),
        "app.js" | "app-0222.js" | "app-0223.js" | "app-0224.js" | "app-0225.js" | "app-0226.js" | "app-0227.js" | "app-0228.js" | "app-0229.js" | "app-0230.js" | "app-0231.js" | "app-0232.js" | "app-0233.js" => ("text/javascript", include_bytes!("pwa/app.js")),
        "remote-0230.js" => ("text/javascript", include_bytes!("pwa/remote.js")),
        "workspace.js" | "workspace-0226.js" | "workspace-0227.js" | "workspace-0232.js" | "workspace-0233.js" => ("text/javascript", include_bytes!("pwa/workspace.js")),
        "media.js" => ("text/javascript", include_bytes!("pwa/media.js")),
        "transfers.js" => ("text/javascript", include_bytes!("pwa/transfers.js")),
        "optical.js" | "optical-0223.js" | "optical-0226.js" | "optical-0227.js" | "optical-0229.js" => ("text/javascript", include_bytes!("pwa/optical.js")),
        "nearby.js" | "nearby-0223.js" | "nearby-0224.js" | "nearby-0226.js" | "nearby-0227.js" | "nearby-0229.js" => ("text/javascript", include_bytes!("pwa/nearby.js")),
        "storage-worker.js" => ("text/javascript", include_bytes!("pwa/storage-worker.js")),
        "qr-libs.js" => ("text/javascript", include_bytes!("pwa/qr-libs.js")),
        "sw.js" => ("text/javascript", include_bytes!("pwa/sw.js")),
        "manifest.webmanifest" => (
            "application/manifest+json",
            include_bytes!("pwa/manifest.webmanifest"),
        ),
        "icon-180.png" => ("image/png", include_bytes!("pwa/icon-180.png")),
        "icon-192.png" => ("image/png", include_bytes!("pwa/icon-192.png")),
        "icon-512.png" => ("image/png", include_bytes!("pwa/icon-512.png")),
        "third-party.txt" => (
            "text/plain; charset=utf-8",
            include_bytes!("pwa/third-party.txt"),
        ),
        _ => return Err((StatusCode::NOT_FOUND, "App asset unavailable")),
    };
    Ok((
        [
            (header::CONTENT_TYPE, kind),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    ))
}

async fn files(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    Query(query): Query<FileQuery>,
) -> Api<impl IntoResponse> {
    let (root, revision) = share.library_snapshot(&token, query.revision)?;
    let (entries, stamp) = tokio::task::spawn_blocking(move || {
        let items = read_directory(&root, &query.path)?;
        let stamp = directory_stamp(&items);
        Ok::<_, io::Error>((directory_entries(items, &query.path), stamp))
    })
    .await
    .map_err(internal)?
    .map_err(|_| (StatusCode::NOT_FOUND, "Folder unavailable"))?;
    Ok((
        [
            ("x-molo-revision", HeaderValue::from(revision)),
            ("cache-control", HeaderValue::from_static("no-store")),
            (
                "x-molo-folder-stamp",
                HeaderValue::from_str(&stamp).map_err(internal)?,
            ),
        ],
        Json(entries),
    ))
}

async fn file(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    Query(query): Query<FileQuery>,
    request: Request<Body>,
) -> Api<Response> {
    let (root, _) = share.library_snapshot(&token, query.revision)?;
    let download = query.download;
    let relative = query.path;
    let (root, relative, path, metadata) = tokio::task::spawn_blocking(move || {
        let path = resolve(&root, &relative)?;
        let metadata = path.metadata()?;
        Ok::<_, io::Error>((root, relative, path, metadata))
    })
    .await
    .map_err(internal)?
    .map_err(|_| (StatusCode::NOT_FOUND, "File unavailable"))?;
    if metadata.is_dir() && download {
        return folder_download(&share, root, relative, &path, request.method());
    }
    if !metadata.is_file() {
        return Err((StatusCode::NOT_FOUND, "File unavailable"));
    }
    let inline = !download
        && (mime_guess::from_path(&path)
            .first_raw()
            .is_some_and(|m| m.starts_with("video/"))
            || path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(crate::is_image));
    let disposition = (!inline)
        .then(|| attachment(&path.file_name().unwrap_or_default().to_string_lossy()))
        .transpose()?;
    let mut response = ServeFile::new(path)
        .oneshot(request)
        .await
        .map_err(internal)?
        .into_response();
    response
        .headers_mut()
        .insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    if let Some(disposition) = disposition {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            "application/octet-stream".parse().unwrap(),
        );
        response.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            disposition,
        );
    }
    Ok(response)
}

fn attachment(name: &str) -> Api<HeaderValue> {
    let escaped = url::form_urlencoded::byte_serialize(name.as_bytes())
        .collect::<String>()
        .replace('+', "%20");
    HeaderValue::from_str(&format!("attachment; filename*=UTF-8''{escaped}")).map_err(internal)
}

fn folder_download(
    share: &Share,
    root: PathBuf,
    relative: String,
    path: &Path,
    method: &axum::http::Method,
) -> Api<Response> {
    let mut name = folder_name(path);
    if !archive_component(&name) {
        name = "Shared folder".into();
    }
    let disposition = attachment(&format!("{name}.zip"))?;
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static("application/zip")),
        (header::CONTENT_DISPOSITION, disposition),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
    ];
    if *method == axum::http::Method::HEAD {
        return Ok((headers, Body::empty()).into_response());
    }
    let permit = share.archive_slots.clone().try_acquire_owned().map_err(|_| {
        (StatusCode::SERVICE_UNAVAILABLE, "Other folder downloads are in progress. Try again.")
    })?;
    let (sender, receiver) = tokio::sync::mpsc::channel(4);
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async {
        receiver.recv().await.map(|chunk| (chunk, receiver))
    });
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let output = io::BufWriter::with_capacity(64 * 1024, ArchiveOutput(sender.clone()));
        let mut archive = ZipWriter::new_stream(output);
        let result = append_directory(&mut archive, &root, &relative, &name).and_then(|()| {
            archive.finish()?.into_inner().flush()?;
            Ok(())
        });
        if result.is_err() {
            let _ = sender.blocking_send(Err(io::Error::other("Could not archive the shared folder")));
        }
    });
    Ok((headers, Body::from_stream(stream)).into_response())
}

fn archive_component(name: &str) -> bool {
    !name.contains(['\\', ':']) && !name.trim_end_matches(['.', ' ']).is_empty()
}

struct ArchiveOutput(tokio::sync::mpsc::Sender<io::Result<Vec<u8>>>);

impl Write for ArchiveOutput {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0
            .blocking_send(Ok(data.to_vec()))
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn append_directory<W: Write + io::Seek>(
    archive: &mut ZipWriter<W>,
    root: &Path,
    relative: &str,
    archive_path: &str,
) -> zip::result::ZipResult<()> {
    archive.add_directory(archive_path, SimpleFileOptions::default())?;
    for (name, metadata) in read_directory(root, relative)? {
        if !archive_component(&name) {
            continue;
        }
        let path = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        let member = format!("{archive_path}/{name}");
        if metadata.is_dir() {
            append_directory(archive, root, &path, &member)?;
        } else {
            let mut file = fs::File::open(resolve(root, &path)?)?;
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .compression_level(Some(1))
                .large_file(file.metadata()?.len() >= 0xff00_0000);
            archive.start_file(member, options)?;
            io::copy(&mut file, archive)?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct ThumbnailQuery {
    path: String,
    revision: Option<u64>,
    at: Option<u64>,
}

async fn thumbnail(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    Query(query): Query<ThumbnailQuery>,
) -> Api<impl IntoResponse> {
    let (root, revision) = share.library_snapshot(&token, query.revision)?;
    let unavailable = (StatusCode::NOT_FOUND, "Thumbnail unavailable");
    let provider = share.thumbnail_provider.ok_or(unavailable)?;
    let permit = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        share.thumbnail_slots.clone().acquire_owned(),
    )
    .await
    .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "Thumbnail decoder is busy"))?
    .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "Thumbnail decoder is busy"))?;
    let (content_type, bytes) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let path = resolve(&root, &query.path).ok()?;
        let is_video = mime_guess::from_path(&path)
            .first_raw()
            .is_some_and(|kind| kind.starts_with("video/"));
        let is_image = query.at.is_none()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(crate::is_image);
        if !path.is_file() || !(is_video || is_image) {
            return None;
        }
        provider(&path, query.at)
    })
    .await
    .map_err(internal)?
    .ok_or(unavailable)?;
    share.library_snapshot(&token, Some(revision))?;
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(at) = query.at {
        headers.insert("x-molo-frame-at", HeaderValue::from(at));
    }
    Ok((headers, bytes))
}

#[derive(Deserialize)]
struct UploadQuery {
    name: String,
    bytes: Option<u64>,
}

async fn upload(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    Query(query): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Api<StatusCode> {
    receive_file(&share, query, headers, body, || {
        share.root(&token).map(|_| ())
    })
    .await
}

async fn upload_to_inbox(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    Query(query): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Api<StatusCode> {
    receive_file(&share, query, headers, body, || {
        if matches!(Uuid::parse_str(&token), Ok(id) if id == share.inbox_token) {
            Ok(())
        } else {
            Err((StatusCode::NOT_FOUND, "Inbox unavailable"))
        }
    })
    .await
}

async fn receive_file(
    share: &Share,
    query: UploadQuery,
    headers: HeaderMap,
    body: Body,
    authorize: impl Fn() -> Api<()>,
) -> Api<StatusCode> {
    authorize()?;
    let name = query.name.trim().trim_end_matches('.');
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if name.is_empty()
        || name.len() > 200
        || name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || matches!(
            stem.as_str(),
            "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
        )
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem
                .chars()
                .nth(3)
                .is_some_and(|c| "0123456789¹²³".contains(c)))
    {
        return Err((StatusCode::BAD_REQUEST, "Invalid upload filename"));
    }
    let temporary = tempfile::NamedTempFile::new_in(&share.staging).map_err(internal)?;
    let advertised_length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let mut progress = Incoming::new(share, name, advertised_length.or(query.bytes));
    let mut output = tokio::fs::File::from_std(temporary.reopen().map_err(internal)?);
    let mut stream = body.into_data_stream();
    while let Some(part) = stream.next().await {
        let part = part.map_err(internal)?;
        output.write_all(&part).await.map_err(internal)?;
        progress.add(part.len() as u64);
    }
    if advertised_length.is_some_and(|total| total != progress.transfer.received) {
        return Err((StatusCode::BAD_REQUEST, "Incomplete upload"));
    }
    output.flush().await.map_err(internal)?;
    drop(output);
    authorize()?;
    let path = share.inbox.join(name);
    let saved = match temporary.persist_noclobber(path) {
        Ok(_) => name.to_owned(),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            let saved = format!("{}-{name}", Uuid::new_v4().simple());
            let path = share.inbox.join(&saved);
            error.file.persist_noclobber(path).map_err(internal)?;
            saved
        }
        Err(error) => return Err(internal(error)),
    };
    progress.finish(saved);
    Ok(StatusCode::CREATED)
}

struct Incoming<'a> {
    share: &'a Share,
    transfer: Transfer,
    started: Instant,
    last_update: Instant,
}

impl<'a> Incoming<'a> {
    fn new(share: &'a Share, name: &str, total: Option<u64>) -> Self {
        let transfer = Transfer {
            id: Uuid::new_v4().simple().to_string(),
            name: name.into(),
            received: 0,
            total,
            speed: 0,
            complete: false,
        };
        share.transfers.lock().unwrap().insert(0, transfer.clone());
        let now = Instant::now();
        Self {
            share,
            transfer,
            started: now,
            last_update: now,
        }
    }

    fn add(&mut self, bytes: u64) {
        self.transfer.received += bytes;
        if self.last_update.elapsed() >= Duration::from_millis(220) {
            self.transfer.speed =
                (self.transfer.received as f64 / self.started.elapsed().as_secs_f64()) as u64;
            self.last_update = Instant::now();
            let mut list = self.share.transfers.lock().unwrap();
            if let Some(item) = list.iter_mut().find(|item| item.id == self.transfer.id) {
                *item = self.transfer.clone();
            }
        }
    }

    fn finish(mut self, name: String) {
        self.transfer.name = name;
        self.transfer.total = Some(self.transfer.received);
        self.transfer.complete = true;
        let mut list = self.share.transfers.lock().unwrap();
        list.retain(|item| item.id != self.transfer.id);
        list.insert(0, self.transfer.clone());
        let mut complete = 0;
        list.retain(|item| {
            complete += usize::from(item.complete);
            !item.complete || complete <= 12
        });
    }
}

impl Drop for Incoming<'_> {
    fn drop(&mut self) {
        if !self.transfer.complete {
            self.share
                .transfers
                .lock()
                .unwrap()
                .retain(|item| item.id != self.transfer.id);
        }
    }
}

async fn start_broadcast(
    AxumState(share): AxumState<Share>,
    Route(id): Route<String>,
) -> Api<StatusCode> {
    let library = share.library.read().unwrap();
    let transfer = library
        .broadcast
        .as_ref()
        .filter(|transfer| transfer.manifest.id == id)
        .ok_or((StatusCode::NOT_FOUND, "QR transfer ended"))?;
    transfer.start();
    Ok(StatusCode::NO_CONTENT)
}

async fn repair(
    AxumState(share): AxumState<Share>,
    Route(id): Route<String>,
    Json(indexes): Json<Vec<u64>>,
) -> Api<Json<Vec<Frame>>> {
    let broadcast = share
        .library
        .read()
        .unwrap()
        .broadcast
        .clone()
        .filter(|transfer| transfer.manifest.id == id)
        .ok_or((StatusCode::NOT_FOUND, "QR transfer ended"))?;
    tokio::task::spawn_blocking(move || broadcast.repair(&indexes))
        .await
        .map_err(internal)?
        .map(Json)
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid chunk request"))
}

fn internal(_: impl std::fmt::Display) -> (StatusCode, &'static str) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Could not complete the request",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    #[cfg(windows)]
    #[tokio::test]
    async fn desktop_scan_requires_the_local_origin_and_consumes_one_code() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let share = Share::start(scratch.path().join("inbox"), 0)?;
        let (send, receive) = std::sync::mpsc::channel();
        let launch = share.open_desktop_scanner(move |code| send.send(code).unwrap());
        let url = url::Url::parse(&launch)?;
        let token = url.fragment().unwrap().strip_prefix("desktop=").unwrap();
        let host = format!("127.0.0.1:{}", share.port);
        let origin = format!("http://{host}");
        let router = share.router();
        let request = |peer: &str, origin: &str, token: &str| {
            Request::post("/app/desktop-scan")
                .header("Host", &host)
                .header("Origin", origin)
                .header("X-Molo-Scan", token)
                .extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()))
                .body(Body::from(r#""MOLODESK:sample""#))
                .unwrap()
        };
        for (peer, origin, token, status) in [
            ("192.168.1.10:42000", origin.as_str(), token, StatusCode::FORBIDDEN),
            ("127.0.0.1:42000", "http://example.test", token, StatusCode::FORBIDDEN),
            ("127.0.0.1:42000", origin.as_str(), "wrong", StatusCode::GONE),
            ("127.0.0.1:42000", origin.as_str(), token, StatusCode::NO_CONTENT),
            ("127.0.0.1:42000", origin.as_str(), token, StatusCode::GONE),
        ] {
            assert_eq!(router.clone().oneshot(request(peer, origin, token)).await?.status(), status);
        }
        assert_eq!(receive.try_recv()?, "MOLODESK:sample");
        Ok(())
    }

    #[tokio::test]
    async fn downloads_a_folder_with_nested_files_and_empty_directories() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("shared");
        let folder = root.join("Trip café");
        fs::create_dir_all(folder.join("photos/empty"))?;
        fs::write(folder.join("photos/photo.txt"), b"nested contents")?;
        fs::write(root.join("outside.txt"), b"outside")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("outside.txt"), folder.join("link.txt"))?;
        let share = Share::start(scratch.path().join("inbox"), 0)?;
        share.set_folder(Some(&root))?;
        let (token, revision) = {
            let library = share.library.read().unwrap();
            (library.token, library.revision)
        };
        let router = share.router();
        let request = |path: &str, download: bool, revision: u64| {
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("path", path)
                .append_pair("download", &download.to_string())
                .append_pair("revision", &revision.to_string())
                .finish();
            Request::builder()
                .uri(format!("/s/{token}/file?{query}"))
                .body(Body::empty())
                .unwrap()
        };
        let response = router.clone().oneshot(request("Trip café", true, revision)).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/zip");
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION],
            "attachment; filename*=UTF-8''Trip%20caf%C3%A9.zip",
        );
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await?;
        let mut archive = zip::ZipArchive::new(io::Cursor::new(bytes))?;
        assert_eq!(archive.len(), 4);
        assert!(archive.by_name("Trip café/photos/empty/")?.is_dir());
        let mut contents = Vec::new();
        io::Read::read_to_end(&mut archive.by_name("Trip café/photos/photo.txt")?, &mut contents)?;
        assert_eq!(contents, b"nested contents");
        let mut head = request("Trip café", true, revision);
        *head.method_mut() = axum::http::Method::HEAD;
        let response = router.clone().oneshot(head).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/zip");
        assert!(to_bytes(response.into_body(), 0).await?.is_empty());
        for (path, download, revision, expected) in [
            ("../", true, revision, StatusCode::NOT_FOUND),
            ("Trip café", false, revision, StatusCode::NOT_FOUND),
            ("Trip café", true, revision + 1, StatusCode::CONFLICT),
            ("", true, revision, StatusCode::OK),
        ] {
            let response = router.clone().oneshot(request(path, download, revision)).await?;
            assert_eq!(response.status(), expected);
            if expected == StatusCode::OK {
                let bytes = to_bytes(response.into_body(), 1024 * 1024).await?;
                let mut archive = zip::ZipArchive::new(io::Cursor::new(bytes))?;
                assert!(archive.by_name("shared/outside.txt")?.is_file());
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn discovered_share_requires_current_session_password() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let folder = scratch.path().join("shared");
        fs::create_dir(&folder)?;
        let share = Share::start(scratch.path().join("inbox"), 0)?;
        share.library.write().unwrap().discoverable = true;
        let router = share.clone().router();
        let join = |password: String| {
            router.clone().oneshot(
                Request::post("/discovery/join")
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .body(Body::from(password))
                    .unwrap(),
            )
        };
        assert_eq!(join(String::new()).await?.status(), StatusCode::NOT_FOUND);

        share.set_folder(Some(&folder))?;
        let password = share.discovery_password().unwrap();
        let invite = share.link_at(Some(Ipv4Addr::new(192, 168, 1, 2))).unwrap();
        let manual = crate::manual_invite(&invite, &password).unwrap();
        let code = manual.path().strip_prefix("/j/").unwrap();
        assert_eq!(code.len(), 8);
        assert!(code.bytes().all(|byte| matches!(byte, b'2'..=b'9' | b'A'..=b'H' | b'J'..=b'N' | b'P'..=b'Z')));
        let open_invite = |path: &str| {
            router.clone().oneshot(Request::get(path).body(Body::empty()).unwrap())
        };
        assert_eq!(open_invite("/j/123").await?.status(), StatusCode::NOT_FOUND);
        let wrong_code = format!("/j/{}{}", if code.starts_with('A') { 'B' } else { 'A' }, &code[1..]);
        assert_eq!(open_invite(&wrong_code).await?.status(), StatusCode::NOT_FOUND);
        let redirect = open_invite(manual.path()).await?;
        assert_eq!(redirect.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(redirect.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(redirect.headers()[header::LOCATION], crate::local_link(&invite).unwrap().path());
        assert_eq!(join(code.to_owned()).await?.status(), StatusCode::OK);
        assert_eq!(join(code.to_ascii_lowercase()).await?.status(), StatusCode::OK);
        assert_eq!(join(String::new()).await?.status(), StatusCode::FORBIDDEN);
        assert_eq!(join("X".repeat(12)).await?.status(), StatusCode::FORBIDDEN);
        let response = join(password.to_ascii_lowercase()).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let link = to_bytes(response.into_body(), 64).await?;
        let files = format!("{}files", std::str::from_utf8(&link)?);
        let browse = || {
            router
                .clone()
                .oneshot(Request::get(&files).body(Body::empty()).unwrap())
        };
        assert_eq!(browse().await?.status(), StatusCode::OK);

        share.set_folder(None)?;
        assert_eq!(open_invite(manual.path()).await?.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            join(password.clone()).await?.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(browse().await?.status(), StatusCode::NOT_FOUND);
        share.set_folder(Some(&folder))?;
        assert_eq!(join(password).await?.status(), StatusCode::FORBIDDEN);
        Ok(())
    }

    #[tokio::test]
    async fn paired_devices_and_directory_changes_are_tracked_on_the_same_share() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let first = scratch.path().join("first");
        let second = scratch.path().join("second");
        fs::create_dir_all(first.join("nested"))?;
        fs::create_dir(&second)?;
        fs::write(first.join("nested/old.txt"), "old")?;
        let share = Share::start(scratch.path().join("inbox"), 0)?;
        share.set_folder(Some(&first))?;
        let token = share.library.read().unwrap().token;
        let device = Uuid::new_v4();
        let router = share.clone().router();
        let watch = |token, path| {
            Request::builder()
                .uri(format!("/s/{token}/library?path={path}"))
                .header("x-molo-device", device.to_string())
                .header("x-molo-device-name", "Test phone")
                .body(Body::empty())
        };
        let rejected = router
            .clone()
            .oneshot(watch(Uuid::new_v4(), "nested")?)
            .await?;
        assert_eq!(rejected.status(), StatusCode::NOT_FOUND);
        assert!(share.connected_devices().is_empty());
        let listing = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{token}/files?path=nested"))
                    .body(Body::empty())?,
            )
            .await?;
        let stamp = listing.headers()["x-molo-folder-stamp"]
            .to_str()?
            .to_owned();
        let before: serde_json::Value = serde_json::from_slice(
            &to_bytes(
                router
                    .clone()
                    .oneshot(watch(token, "nested")?)
                    .await?
                    .into_body(),
                4096,
            )
            .await?,
        )?;
        assert_eq!(before["directory"]["stamp"], stamp);
        assert_eq!(before["guest_devices"], 1);
        assert_eq!(share.connected_devices(), ["Test phone"]);
        fs::write(first.join("nested/new.txt"), "new")?;
        let updated: serde_json::Value = serde_json::from_slice(
            &to_bytes(
                router
                    .clone()
                    .oneshot(watch(token, "nested")?)
                    .await?
                    .into_body(),
                4096,
            )
            .await?,
        )?;
        assert_ne!(before["directory"]["stamp"], updated["directory"]["stamp"]);
        assert_eq!(before["revision"], updated["revision"]);
        assert_eq!(updated["guest_devices"], 1);
        assert_eq!(share.connected_devices(), ["Test phone"]);
        share.set_folder(Some(&second))?;
        let switched: serde_json::Value = serde_json::from_slice(
            &to_bytes(
                router
                    .clone()
                    .oneshot(watch(token, "nested")?)
                    .await?
                    .into_body(),
                4096,
            )
            .await?,
        )?;
        assert_eq!(switched["name"], "second");
        assert!(switched["directory"]["stamp"].is_null());
        assert_ne!(before["revision"], switched["revision"]);
        assert_eq!(share.connected_devices(), ["Test phone"]);
        share
            .library
            .write()
            .unwrap()
            .devices
            .get_mut(&device)
            .unwrap()
            .seen = Instant::now() - DEVICE_TIMEOUT;
        assert!(share.connected_devices().is_empty());
        router.clone().oneshot(watch(token, "")?).await?;
        assert_eq!(share.connected_devices(), ["Test phone"]);
        share.set_folder(None)?;
        assert!(share.connected_devices().is_empty());
        assert_eq!(
            router.oneshot(watch(token, "")?).await?.status(),
            StatusCode::NOT_FOUND
        );
        Ok(())
    }

    #[tokio::test]
    async fn short_party_invite_resolves_until_the_party_ends() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let share = Share::start(scratch.path().join("inbox"), 0)?;
        let folder = scratch.path().join("shared");
        fs::create_dir(&folder)?;
        share.set_folder(Some(&folder))?;
        let invite = share.link_at(Some(Ipv4Addr::new(192, 168, 1, 2))).unwrap();
        let url = url::Url::parse(&invite)?;
        let path = url.path();
        assert_eq!(path.strip_prefix("/p/").unwrap().len(), 22);
        let canonical = crate::local_link(&invite).unwrap();
        assert!(canonical.path().starts_with("/s/"));
        assert!(crate::local_link(&invite.replace("192.168.1.2", "8.8.8.8")).is_none());
        assert!(crate::local_link(&format!("{invite}?extra=1")).is_none());
        let request = |path: &str| Request::builder().uri(path).body(Body::empty());
        let router = share.clone().router();
        for path in [path.to_owned(), format!("{path}/")] {
            let response = router.clone().oneshot(request(&path)?).await?;
            assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
            assert_eq!(response.headers()[header::LOCATION], canonical.path());
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
        let response = router.clone().oneshot(request(canonical.path())?).await?;
        assert_eq!(response.status(), StatusCode::OK);
        share.set_folder(None)?;
        share.set_folder(Some(&folder))?;
        let response = router.oneshot(request(path)?).await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        Ok(())
    }

    #[tokio::test]
    async fn web_app_assets_are_public_but_inbox_actions_are_token_scoped() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let share = Share::start(scratch.path().join("inbox"), 0)?;
        let inbox = format!("/r/{}/", share.inbox_token);
        let router = share.router();
        for path in ["/app/", inbox.as_str()] {
            let response = router
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty())?)
                .await?;
            assert_eq!(response.status(), StatusCode::OK);
            let body = to_bytes(response.into_body(), 32 * 1024).await?;
            assert!(std::str::from_utf8(&body)?.contains("/app/manifest.webmanifest"));
        }
        let manifest = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/app/manifest.webmanifest")
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(
            manifest.headers()[header::CONTENT_TYPE],
            "application/manifest+json"
        );
        let json: serde_json::Value =
            serde_json::from_slice(&to_bytes(manifest.into_body(), 4096).await?)?;
        assert_eq!(json["start_url"], "/app/");
        let rejected = router
            .oneshot(
                Request::builder()
                    .uri(format!("/r/{}/", Uuid::new_v4()))
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(rejected.status(), StatusCode::NOT_FOUND);
        Ok(())
    }

    #[tokio::test]
    async fn inbox_link_receives_without_exposing_a_shared_folder() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let inbox = scratch.path().join("inbox");
        let share = Share::start(inbox.clone(), 0)?;
        assert!(share.folder().is_none());
        let token = share.inbox_token;
        let router = share.router();
        let upload = |id| {
            Request::builder()
                .method("POST")
                .uri(format!("/r/{id}/upload?name=transfer.bin"))
                .body(Body::from("PC to PC"))
        };
        let id = Uuid::new_v4();
        let rejected = router.clone().oneshot(upload(id)?).await?;
        assert_eq!(rejected.status(), StatusCode::NOT_FOUND);
        assert_eq!(fs::read_dir(&inbox)?.count(), 0);
        let accepted = router.clone().oneshot(upload(token)?).await?;
        assert_eq!(accepted.status(), StatusCode::CREATED);
        assert_eq!(fs::read(inbox.join("transfer.bin"))?, b"PC to PC");
        let browsed = router
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{token}/files"))
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(browsed.status(), StatusCode::NOT_FOUND);
        Ok(())
    }

    #[tokio::test]
    async fn paired_clients_follow_folder_switches_until_sharing_stops() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let first = scratch.path().join("First");
        let second = scratch.path().join("Second");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        fs::write(first.join("same.txt"), b"old")?;
        fs::write(second.join("same.txt"), b"new")?;
        let share = Share::start(scratch.path().join("inbox"), 0)?;
        share.set_folder(Some(&first))?;
        let token = share.library.read().unwrap().token;
        let revision = share.library.read().unwrap().revision;
        let router = share.clone().router();
        share.set_folder(Some(&second))?;
        assert_eq!(share.library.read().unwrap().token, token);
        let request = |path: &str| {
            Request::builder()
                .uri(format!("/s/{token}/{path}"))
                .body(Body::empty())
        };
        let info = router.clone().oneshot(request("library")?).await?;
        assert_eq!(info.status(), StatusCode::OK);
        let info: serde_json::Value =
            serde_json::from_slice(&to_bytes(info.into_body(), 4096).await?)?;
        assert_eq!(info["name"], "Second");
        assert_eq!(info["revision"], revision + 1);
        let stale = router
            .clone()
            .oneshot(request(&format!("file?path=same.txt&revision={revision}"))?)
            .await?;
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        let file = router
            .clone()
            .oneshot(request("file?path=same.txt")?)
            .await?;
        assert_eq!(to_bytes(file.into_body(), 64).await?, "new");
        share.set_folder(None)?;
        share.set_folder(Some(&second))?;
        assert_eq!(
            router.oneshot(request("library")?).await?.status(),
            StatusCode::NOT_FOUND
        );
        Ok(())
    }

    #[tokio::test]
    async fn browse_stream_upload_repair_and_stop() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().join("share");
        let inbox = scratch.path().join("inbox");
        fs::create_dir_all(root.join("Movies"))?;
        fs::write(root.join("Movies/Clip #1.mp4"), b"0123456789")?;
        fs::write(root.join("Poster.png"), b"preview")?;
        let share = Share::start(inbox.clone(), 0)?;
        share.set_folder(Some(&root))?;
        let token = share.library.read().unwrap().token.simple();
        let router = share.clone().router();
        let listing = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{token}/files?path=Movies"))
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(listing.status(), StatusCode::OK);
        let entries: Vec<Entry> =
            serde_json::from_slice(&to_bytes(listing.into_body(), 4096).await?)?;
        assert_eq!(entries[0].name, "Clip #1.mp4");
        assert!(entries[0].video);

        let file = format!("/s/{token}/file?path=Movies%2FClip+%231.mp4");
        let partial = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&file)
                    .header(header::RANGE, "bytes=3-5")
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(to_bytes(partial.into_body(), 64).await?, "345");

        let listing = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{token}/files"))
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(listing.status(), StatusCode::OK);
        let entries: Vec<Entry> =
            serde_json::from_slice(&to_bytes(listing.into_body(), 4096).await?)?;
        assert!(
            entries
                .iter()
                .any(|entry| entry.directory && entry.name == "Movies")
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.image && entry.name == "Poster.png")
        );
        let preview = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{token}/file?path=Poster.png"))
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(preview.status(), StatusCode::OK);
        assert_eq!(preview.headers()[header::CONTENT_TYPE], "image/png");

        for contents in ["first", "second"] {
            let upload = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/s/{token}/upload?name=notes.txt"))
                        .body(Body::from(contents))?,
                )
                .await?;
            assert_eq!(upload.status(), StatusCode::CREATED);
        }
        assert_eq!(fs::read(inbox.join("notes.txt"))?, b"first");
        assert_eq!(fs::read_dir(&inbox)?.count(), 2);
        let completed = share.transfers();
        assert_eq!(completed.len(), 2);
        assert_eq!(completed[0].received, 6);
        assert_eq!(completed[0].total, Some(6));
        assert!(completed.iter().all(|transfer| transfer.complete));
        assert!(fs::read_dir(&root)?.all(|entry| entry.unwrap().file_name() != "notes.txt"));

        let mut source = tempfile::tempfile()?;
        std::io::Write::write_all(&mut source, &[7; 600])?;
        let transfer = Arc::new(Broadcast::new(
            "notes.txt".into(),
            source,
            Some("http://192.168.1.1:48732".into()),
            480,
        )?);
        let id = transfer.manifest.id.clone();
        share.set_broadcast(Some(transfer.clone()));
        for (code, expected) in [
            (token.to_string(), StatusCode::NOT_FOUND),
            (id.clone(), StatusCode::NO_CONTENT),
        ] {
            assert!(!transfer.started());
            let start = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/s/{code}/start"))
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(start.status(), expected);
        }
        assert!(transfer.started());
        let repair = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/s/{id}/repair"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("[1]"))?,
            )
            .await?;
        let frames: Vec<Frame> =
            serde_json::from_slice(&to_bytes(repair.into_body(), 4096).await?)?;
        assert!(matches!(frames.as_slice(), [Frame::Chunk { index: 1, .. }]));

        share.set_folder(None)?;
        let denied = router
            .oneshot(Request::builder().uri(&file).body(Body::empty())?)
            .await?;
        assert_eq!(denied.status(), StatusCode::NOT_FOUND);
        Ok(())
    }
}
