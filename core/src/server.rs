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
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;
use tower::ServiceExt;
use tower_http::services::ServeFile;
use uuid::Uuid;

type Api<T> = std::result::Result<T, (StatusCode, &'static str)>;
pub type ThumbnailProvider = fn(&Path, Option<u64>) -> Option<(&'static str, Vec<u8>)>;

#[derive(Default)]
struct Library {
    root: Option<PathBuf>,
    token: Uuid,
    revision: u64,
    broadcast: Option<Arc<Broadcast>>,
    devices: HashMap<Uuid, DevicePresence>,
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
                library.devices.clear();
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
            "{}/s/{}/",
            self.origin_at(address)?,
            library.token.simple()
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

    pub fn origin_at(&self, address: Option<Ipv4Addr>) -> Option<String> {
        if let Some(ip) = address.and_then(|ip| private_ipv4(ip.into())) {
            return Some(format!("http://{ip}:{}", self.port));
        }
        #[cfg(target_os = "android")]
        {
            let ip = if_addrs::get_if_addrs()
                .ok()?
                .into_iter()
                .filter(|interface| {
                    ["wlan", "swlan", "ap", "eth"]
                        .iter()
                        .any(|prefix| interface.name.starts_with(prefix))
                })
                .filter_map(|interface| private_ipv4(interface.ip()))
                .min_by_key(Ipv4Addr::is_link_local)?;
            Some(format!("http://{ip}:{}", self.port))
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

    pub fn router(self) -> Router {
        Router::new()
            .route("/app/", get(web_app))
            .route("/app/{asset}", get(web_asset))
            .route("/s/{token}/", get(web))
            .route("/s/{token}/files", get(files))
            .route("/s/{token}/library", get(library_info))
            .route("/s/{token}/file", get(file))
            .route("/s/{token}/thumbnail", get(thumbnail))
            .route("/s/{token}/upload", post(upload))
            .route("/r/{token}/", get(web_inbox))
            .route("/r/{token}/upload", post(upload_to_inbox))
            .route("/s/{token}/start", post(start_broadcast))
            .route("/s/{token}/repair", post(repair))
            .with_state(self)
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

#[derive(Serialize)]
struct LibraryInfo {
    revision: u64,
    name: String,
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
    let (root, revision) = share.library_snapshot(&token, None)?;
    if let Some(id) = headers
        .get("x-molo-device")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
    {
        let name = headers
            .get("x-molo-device-name")
            .and_then(|value| value.to_str().ok())
            .and_then(device_label)
            .unwrap_or_else(|| "Nearby device".into());
        let mut library = share.library.write().unwrap();
        if Uuid::parse_str(&token) == Ok(library.token) && library.root.is_some() {
            library
                .devices
                .retain(|_, device| device.seen.elapsed() < DEVICE_TIMEOUT);
            if library.devices.len() < 64 || library.devices.contains_key(&id) {
                library.devices.insert(
                    id,
                    DevicePresence {
                        name,
                        seen: Instant::now(),
                    },
                );
            }
        }
    }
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
        "app.css" => ("text/css", include_bytes!("pwa/app.css")),
        "app.js" => ("text/javascript", include_bytes!("pwa/app.js")),
        "media.js" => ("text/javascript", include_bytes!("pwa/media.js")),
        "transfers.js" => ("text/javascript", include_bytes!("pwa/transfers.js")),
        "optical.js" => ("text/javascript", include_bytes!("pwa/optical.js")),
        "nearby.js" => ("text/javascript", include_bytes!("pwa/nearby.js")),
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
    let path = tokio::task::spawn_blocking(move || {
        resolve(&root, &query.path).and_then(|path| {
            if path.is_file() {
                Ok(path)
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        })
    })
    .await
    .map_err(internal)?
    .map_err(|_| (StatusCode::NOT_FOUND, "File unavailable"))?;
    let inline = !query.download
        && (mime_guess::from_path(&path)
            .first_raw()
            .is_some_and(|m| m.starts_with("video/"))
            || path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(crate::is_image));
    let disposition = (!inline).then(|| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let escaped: String = url::form_urlencoded::byte_serialize(name.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        format!("attachment; filename*=UTF-8''{escaped}")
    });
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
            disposition.parse().map_err(internal)?,
        );
    }
    Ok(response)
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
