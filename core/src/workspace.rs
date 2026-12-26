use super::*;
use axum::routing::delete;
use serde_json::json;
use std::collections::VecDeque;
use url::Url;

const UNAVAILABLE: (StatusCode, &str) = (StatusCode::NOT_FOUND, "Workspace unavailable");
const SIGN_IN: (StatusCode, &str) = (StatusCode::UNAUTHORIZED, "Join the workspace first");
const MAX_LINKS: usize = 4;
const MAX_HOPS: usize = 3;
const MAX_FILE: u64 = 1024 * 1024 * 1024;
const MAX_STORAGE: u64 = 8 * MAX_FILE;
const MEMBER_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Party {
    pub(super) owner: Uuid,
    host_key: Uuid,
    id: Uuid,
    members: HashMap<Uuid, Member>,
    files: VecDeque<Stored>,
    relays: HashMap<Uuid, Relay>,
    tickets: HashMap<Uuid, (Uuid, Instant)>,
    upload_slots: Arc<tokio::sync::Semaphore>,
}

impl Default for Party {
    fn default() -> Self {
        let host_key = Uuid::new_v4();
        let host = Member {
            id: Uuid::new_v4(),
            name: if cfg!(target_os = "android") {
                "Android host"
            } else {
                "Windows host"
            }
            .into(),
            seen: Instant::now(),
            rate: None,
            browser: None,
        };
        Self {
            owner: Uuid::new_v4(),
            host_key,
            id: Uuid::new_v4(),
            members: HashMap::from([(host_key, host)]),
            files: VecDeque::new(),
            relays: HashMap::new(),
            tickets: HashMap::new(),
            upload_slots: Arc::new(tokio::sync::Semaphore::new(4)),
        }
    }
}

struct Member {
    id: Uuid,
    name: String,
    seen: Instant,
    rate: Option<u64>,
    browser: Option<Uuid>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Device {
    id: Uuid,
    name: String,
    rate: Option<u64>,
    can_receive: bool,
}

impl Party {
    fn is_connected(&self, key: &Uuid, member: &Member) -> bool {
        *key == self.host_key || member.seen.elapsed() < MEMBER_TIMEOUT
    }

    fn devices(&self) -> impl Iterator<Item = Device> + '_ {
        self.members
            .iter()
            .filter(|(key, member)| self.is_connected(key, member))
            .map(|(_, member)| Device {
                id: member.id,
                name: member.name.clone(),
                rate: member.rate,
                can_receive: true,
            })
    }
}

#[derive(Clone, Serialize)]
struct FileInfo {
    id: Uuid,
    name: String,
    bytes: u64,
    sender: String,
    sender_id: Option<Uuid>,
    recipient: Option<Uuid>,
    rate: u64,
}

struct Stored {
    info: FileInfo,
    file: Arc<tempfile::NamedTempFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedFile {
    pub id: String,
    pub name: String,
    pub sender: String,
    pub bytes: u64,
}

impl Share {
    pub fn host_direct_files(&self) -> Vec<SharedFile> {
        let library = self.library.read().unwrap();
        let party = &library.workspace;
        let host = party.members[&party.host_key].id;
        party.files.iter().rev()
            .filter(|file| file.info.recipient == Some(host) && file.info.sender_id != Some(host))
            .map(|file| SharedFile::from(&file.info))
            .collect()
    }

    pub fn shared_workspace_files(&self) -> Vec<SharedFile> {
        self.library.read().unwrap().workspace.files.iter().rev()
            .filter(|file| file.info.recipient.is_none())
            .map(|file| SharedFile::from(&file.info))
            .collect()
    }

    pub fn save_shared_workspace_file(&self, id: &str) -> Result<String> {
        let id = Uuid::parse_str(id)?;
        let (source, name) = {
            let library = self.library.read().unwrap();
            let entry = library.workspace.files.iter()
                .find(|file| file.info.id == id && file.info.recipient.is_none())
                .ok_or_else(|| anyhow::anyhow!("This shared file is no longer available."))?;
            (entry.file.clone(), entry.info.name.clone())
        };
        let mut copy = tempfile::NamedTempFile::new_in(&self.staging)?;
        io::copy(&mut source.reopen()?, &mut copy)?;
        let saved = self.inbox.join(&name);
        match copy.persist_noclobber(saved) {
            Ok(_) => Ok(name),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                let name = format!("{}-{name}", Uuid::new_v4().simple());
                error.file.persist_noclobber(self.inbox.join(&name))?;
                Ok(name)
            }
            Err(error) => Err(error.into()),
        }
    }
}

impl From<&FileInfo> for SharedFile {
    fn from(file: &FileInfo) -> Self {
        Self {
            id: file.id.to_string(),
            name: file.name.clone(),
            sender: file.sender.clone(),
            bytes: file.bytes,
        }
    }
}

impl FileInfo {
    fn visible_to(&self, member: Uuid) -> bool {
        self.recipient.is_none_or(|recipient| recipient == member) || self.sender_id == Some(member)
    }
}

#[derive(Clone)]
struct Relay {
    destination: Url,
    rate: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct Group {
    id: Uuid,
    name: String,
    devices: Vec<Device>,
    links: Vec<Edge>,
}

#[derive(Serialize, Deserialize)]
struct Edge {
    id: Uuid,
    label: String,
    rate: Option<u64>,
    group: Option<Box<Group>>,
}

pub(super) fn routes() -> Router<Share> {
    Router::new()
        .route("/s/{token}/workspace/join", post(join))
        .route("/s/{token}/workspace/state", get(state))
        .route("/s/{token}/workspace/files", post(send))
        .route(
            "/s/{token}/workspace/files/{file}/ticket",
            post(download_ticket),
        )
        .route("/s/{token}/workspace/save/{ticket}", get(download))
        .route("/s/{token}/workspace/graph", get(graph))
        .route("/s/{token}/workspace/relays", post(add_relay))
        .route("/s/{token}/workspace/relays/{relay}", delete(remove_relay))
        .route("/s/{token}/workspace/relay-file", post(relay_receive))
}

fn party<'a>(library: &'a mut Library, token: &str) -> Api<&'a mut Party> {
    if Uuid::parse_str(token) != Ok(library.token) || library.root.is_none() {
        return Err(UNAVAILABLE);
    }
    Ok(&mut library.workspace)
}

fn credential(headers: &HeaderMap, name: &'static str) -> Option<Uuid> {
    Uuid::parse_str(headers.get(name)?.to_str().ok()?).ok()
}

fn member<'a>(party: &'a mut Party, headers: &HeaderMap) -> Api<&'a mut Member> {
    let member = credential(headers, "x-molo-member")
        .and_then(|key| party.members.get_mut(&key))
        .ok_or(SIGN_IN)?;
    member.seen = Instant::now();
    Ok(member)
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

async fn join(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    headers: HeaderMap,
    Json(input): Json<Name>,
) -> Api<impl IntoResponse> {
    let mut library = share.library.write().unwrap();
    let party = party(&mut library, &token)?;
    let name = device_label(&input.name).ok_or((StatusCode::BAD_REQUEST, "Enter a device name"))?;
    let is_host = credential(&headers, "x-molo-owner") == Some(party.owner);
    let key = if is_host {
        party.host_key
    } else {
        credential(&headers, "x-molo-member")
            .filter(|key| *key != party.host_key && party.members.contains_key(key))
            .unwrap_or_else(Uuid::new_v4)
    };
    if party.members.len() >= 257 && !party.members.contains_key(&key) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "This workspace has too many devices",
        ));
    }
    let member = party.members.entry(key).or_insert_with(|| Member {
        id: Uuid::new_v4(),
        name: name.clone(),
        seen: Instant::now(),
        rate: None,
        browser: None,
    });
    if !is_host {
        member.name = name;
    }
    member.seen = Instant::now();
    member.browser = credential(&headers, "x-molo-device");
    Ok(Json(
        json!({"key": key, "id": member.id, "name": member.name}),
    ))
}

async fn state(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    headers: HeaderMap,
) -> Api<impl IntoResponse> {
    let mut library = share.library.write().unwrap();
    let name = library
        .root
        .as_deref()
        .map(folder_name)
        .ok_or(UNAVAILABLE)?;
    let browsing: Vec<_> = library
        .devices
        .iter()
        .filter(|(_, device)| device.seen.elapsed() < DEVICE_TIMEOUT)
        .map(|(id, device)| Device {
            id: *id,
            name: device.name.clone(),
            rate: None,
            can_receive: false,
        })
        .collect();
    let party = party(&mut library, &token)?;
    let me = member(party, &headers)?.id;
    let devices: Vec<_> = party
        .devices()
        .chain(browsing.into_iter().filter(|device| {
            !party.members.iter().any(|(key, member)| {
                member.browser == Some(device.id) && party.is_connected(key, member)
            })
        }))
        .collect();
    let files: Vec<_> = party
        .files
        .iter()
        .rev()
        .map(|stored| &stored.info)
        .filter(|file| file.visible_to(me))
        .collect();
    let can_link = credential(&headers, "x-molo-owner") == Some(party.owner);
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "group": party.id, "name": name, "me": me, "devices": devices, "files": files, "can_link": can_link
        })),
    ))
}

#[derive(Deserialize)]
struct SendQuery {
    name: String,
    recipient: Option<Uuid>,
    #[serde(default)]
    via: String,
}

async fn send(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    Query(query): Query<SendQuery>,
    headers: HeaderMap,
    body: Body,
) -> Api<impl IntoResponse> {
    let (id, name) = {
        let mut library = share.library.write().unwrap();
        let member = member(party(&mut library, &token)?, &headers)?;
        (member.id, member.name.clone())
    };
    store_or_relay(share, token, query, body, Some(id), name).await
}

async fn relay_receive(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    Query(query): Query<SendQuery>,
    body: Body,
) -> Api<impl IntoResponse> {
    if query.recipient.is_none() {
        return Err((StatusCode::BAD_REQUEST, "A relay requires a recipient"));
    }
    store_or_relay(share, token, query, body, None, "LAN relay".into()).await
}

async fn store_or_relay(
    share: Share,
    token: String,
    query: SendQuery,
    body: Body,
    sender_id: Option<Uuid>,
    sender: String,
) -> Api<StatusCode> {
    let name = query.name.trim();
    if name.is_empty()
        || name.len() > 200
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|c| c.is_control() || ['<', '>', ':', '"', '/', '\\', '|', '?', '*'].contains(&c))
    {
        return Err((StatusCode::BAD_REQUEST, "Invalid file name"));
    }
    let path = parse_route(&query.via, MAX_HOPS)?;
    let (slot, relay) = {
        let mut library = share.library.write().unwrap();
        let party = party(&mut library, &token)?;
        let slot = party
            .upload_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    "Other transfers are in progress",
                )
            })?;
        let relay = if let Some(hop) = path.first() {
            if query.recipient.is_none() {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "Choose a device to send through a relay",
                ));
            }
            Some(
                party
                    .relays
                    .get(hop)
                    .cloned()
                    .ok_or((StatusCode::NOT_FOUND, "Relay unavailable"))?,
            )
        } else {
            check_recipient(party, query.recipient)?;
            None
        };
        (slot, relay)
    };
    let _slot = slot;
    let start = Instant::now();
    let temporary = tempfile::NamedTempFile::new_in(&share.staging).map_err(internal)?;
    let mut output = tokio::fs::File::from_std(temporary.reopen().map_err(internal)?);
    let mut stream = body.into_data_stream();
    let mut bytes = 0u64;
    while let Some(part) = tokio::time::timeout(Duration::from_secs(20), stream.next())
        .await
        .map_err(|_| (StatusCode::REQUEST_TIMEOUT, "File upload stalled"))?
    {
        let part = part.map_err(internal)?;
        bytes = bytes.saturating_add(part.len() as u64);
        if bytes > MAX_FILE {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                "Workspace files are limited to 1 GiB",
            ));
        }
        output.write_all(&part).await.map_err(internal)?;
    }
    output.flush().await.map_err(internal)?;
    drop(output);
    if let Some(relay) = relay {
        let mut destination = relay
            .destination
            .join("workspace/relay-file")
            .map_err(internal)?;
        destination
            .query_pairs_mut()
            .append_pair("name", name)
            .append_pair("recipient", &query.recipient.unwrap().to_string())
            .append_pair("via", &format_route(&path[1..]));
        let rate = tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let response = agent(Duration::from_secs(300))
                .post(destination.as_str())
                .send(temporary.reopen().map_err(internal)?)
                .map_err(|_| {
                    (
                        StatusCode::BAD_GATEWAY,
                        "The relay could not deliver this file",
                    )
                })?;
            if response.status().as_u16() != 201 {
                return Err((
                    StatusCode::BAD_GATEWAY,
                    "The relay could not deliver this file",
                ));
            }
            Ok(rate(bytes, start.elapsed()))
        })
        .await
        .map_err(internal)??;
        if let Ok(party) = party(&mut share.library.write().unwrap(), &token)
            && let Some(link) = party.relays.get_mut(&path[0])
        {
            link.rate = Some(rate);
        }
        return Ok(StatusCode::CREATED);
    }
    let mut library = share.library.write().unwrap();
    let party = party(&mut library, &token)?;
    let total = party
        .files
        .iter()
        .map(|stored| stored.info.bytes)
        .sum::<u64>();
    if party.files.len() >= 256 || total.saturating_add(bytes) > MAX_STORAGE {
        return Err((
            StatusCode::INSUFFICIENT_STORAGE,
            "The workspace file limit was reached",
        ));
    }
    let rate = rate(bytes, start.elapsed());
    if let Some(member) = party
        .members
        .values_mut()
        .find(|member| Some(member.id) == sender_id)
    {
        member.rate = Some(rate);
    }
    party.files.push_back(Stored {
        info: FileInfo {
            id: Uuid::new_v4(),
            name: name.into(),
            bytes,
            sender,
            sender_id,
            recipient: query.recipient,
            rate,
        },
        file: Arc::new(temporary),
    });
    Ok(StatusCode::CREATED)
}

fn check_recipient(party: &Party, recipient: Option<Uuid>) -> Api<()> {
    if recipient.is_some_and(|id| !party.devices().any(|device| device.id == id)) {
        return Err((StatusCode::CONFLICT, "That device is no longer connected"));
    }
    Ok(())
}

fn rate(bytes: u64, elapsed: Duration) -> u64 {
    (bytes as f64 / elapsed.as_secs_f64().max(0.001)) as u64
}

async fn download_ticket(
    AxumState(share): AxumState<Share>,
    Route((token, file)): Route<(String, Uuid)>,
    headers: HeaderMap,
) -> Api<impl IntoResponse> {
    let mut library = share.library.write().unwrap();
    let party = party(&mut library, &token)?;
    let id = member(party, &headers)?.id;
    if !party
        .files
        .iter()
        .any(|entry| entry.info.id == file && entry.info.visible_to(id))
    {
        return Err((StatusCode::NOT_FOUND, "File unavailable"));
    }
    party
        .tickets
        .retain(|_, (_, created)| created.elapsed() < Duration::from_secs(120));
    if party.tickets.len() >= 512 {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "Too many active download links",
        ));
    }
    let ticket = Uuid::new_v4();
    party.tickets.insert(ticket, (file, Instant::now()));
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "ticket": ticket })),
    ))
}

async fn download(
    AxumState(share): AxumState<Share>,
    Route((token, ticket)): Route<(String, Uuid)>,
    request: Request<Body>,
) -> Api<Response> {
    let (name, stored) = {
        let mut library = share.library.write().unwrap();
        let party = party(&mut library, &token)?;
        let unavailable = (StatusCode::NOT_FOUND, "File unavailable");
        let file = party
            .tickets
            .get(&ticket)
            .filter(|(_, created)| created.elapsed() < Duration::from_secs(120))
            .ok_or(unavailable)?
            .0;
        let stored = party
            .files
            .iter()
            .find(|entry| entry.info.id == file)
            .ok_or(unavailable)?;
        (stored.info.name.clone(), stored.file.clone())
    };
    let mut response = ServeFile::new(stored.path())
        .oneshot(request)
        .await
        .map_err(internal)?
        .into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    response
        .headers_mut()
        .insert(header::CONTENT_DISPOSITION, attachment(&name)?);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[derive(Deserialize)]
struct RelayInput {
    link: String,
}

fn require_owner(party: &Party, headers: &HeaderMap) -> Api<()> {
    if credential(headers, "x-molo-owner") != Some(party.owner) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only the host can link another workspace",
        ));
    }
    Ok(())
}

async fn add_relay(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    headers: HeaderMap,
    Json(input): Json<RelayInput>,
) -> Api<StatusCode> {
    let mut destination = crate::local_link(input.link.trim()).ok_or((
        StatusCode::BAD_REQUEST,
        "Enter a party invite from the other network group",
    ))?;
    let path = format!("{}/", destination.path().trim_end_matches('/'));
    destination.set_path(&path);
    if path
        .strip_prefix("/s/")
        .and_then(|value| Uuid::parse_str(value.trim_end_matches('/')).ok())
        == Uuid::parse_str(&token).ok()
    {
        return Err((StatusCode::BAD_REQUEST, "Choose a different workspace"));
    }
    let mut library = share.library.write().unwrap();
    let party = party(&mut library, &token)?;
    require_owner(party, &headers)?;
    if party
        .relays
        .values()
        .any(|relay| relay.destination == destination)
    {
        return Err((StatusCode::CONFLICT, "This group is already linked"));
    }
    if party.relays.len() >= MAX_LINKS {
        return Err((
            StatusCode::CONFLICT,
            "This group already has four relay links",
        ));
    }
    party.relays.insert(
        Uuid::new_v4(),
        Relay {
            destination,
            rate: None,
        },
    );
    Ok(StatusCode::CREATED)
}

async fn remove_relay(
    AxumState(share): AxumState<Share>,
    Route((token, relay)): Route<(String, Uuid)>,
    headers: HeaderMap,
) -> Api<StatusCode> {
    let mut library = share.library.write().unwrap();
    let party = party(&mut library, &token)?;
    require_owner(party, &headers)?;
    party.relays.remove(&relay);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Default, Deserialize)]
struct GraphQuery {
    #[serde(default)]
    visited: String,
}

async fn graph(
    AxumState(share): AxumState<Share>,
    Route(token): Route<String>,
    Query(query): Query<GraphQuery>,
) -> Api<impl IntoResponse> {
    let mut visited = parse_route(&query.visited, MAX_HOPS)?;
    let (mut group, relays) = {
        let mut library = share.library.write().unwrap();
        let name = library
            .root
            .as_deref()
            .map(folder_name)
            .ok_or(UNAVAILABLE)?;
        let party = party(&mut library, &token)?;
        (
            Group {
                id: party.id,
                name,
                devices: party.devices().collect(),
                links: Vec::new(),
            },
            party.relays.clone(),
        )
    };
    if visited.len() < MAX_HOPS && !visited.contains(&group.id) && !relays.is_empty() {
        visited.push(group.id);
        group.links = futures_util::future::join_all(relays.into_iter().map(|(id, relay)| {
            let visited = visited.clone();
            tokio::task::spawn_blocking(move || {
                let child = fetch_group(&relay.destination, &visited);
                Edge {
                    id,
                    label: relay
                        .destination
                        .host_str()
                        .unwrap_or("Remote group")
                        .into(),
                    rate: relay.rate,
                    group: child.map(Box::new),
                }
            })
        }))
        .await
        .into_iter()
        .filter_map(Result::ok)
        .collect();
    }
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(group)))
}

fn fetch_group(base: &Url, visited: &[Uuid]) -> Option<Group> {
    let mut url = base.join("workspace/graph").ok()?;
    url.query_pairs_mut()
        .append_pair("visited", &format_route(visited));
    let mut reply = agent(Duration::from_secs(4))
        .get(url.as_str())
        .call()
        .ok()?;
    let body = reply
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_vec()
        .ok()?;
    serde_json::from_slice(&body).ok()
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(2)))
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

fn parse_route(value: &str, max: usize) -> Api<Vec<Uuid>> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    let invalid = (StatusCode::BAD_REQUEST, "Invalid relay route");
    if value.len() > max * 37 {
        return Err(invalid);
    }
    value
        .split(',')
        .map(|id| Uuid::parse_str(id).map_err(|_| invalid))
        .collect()
}

fn format_route(ids: &[Uuid]) -> String {
    ids.iter()
        .map(Uuid::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    struct Node {
        _dir: tempfile::TempDir,
        share: Share,
        base: String,
    }

    impl Node {
        fn new() -> Result<Self> {
            let dir = tempfile::tempdir()?;
            let root = dir.path().join("share");
            fs::create_dir(&root)?;
            let share = Share::start(dir.path().join("inbox"), 0)?;
            share.set_folder(Some(&root))?;
            let token = share.library.read().unwrap().token;
            let base = format!("/s/{}/", token.simple());
            Ok(Self {
                _dir: dir,
                share,
                base,
            })
        }

        fn point_to(&self, other: &Self) -> Uuid {
            let id = Uuid::new_v4();
            let url = format!("http://127.0.0.1:{}{}", other.share.port, other.base);
            self.share.library.write().unwrap().workspace.relays.insert(
                id,
                Relay {
                    destination: Url::parse(&url).unwrap(),
                    rate: None,
                },
            );
            id
        }

        async fn call(&self, method: &str, path: &str, key: Option<&str>, body: &str) -> Response {
            let mut request = Request::builder()
                .method(method)
                .uri(format!("{}workspace/{path}", self.base))
                .header("Content-Type", "application/json");
            if let Some(key) = key {
                request = request.header("X-Molo-Member", key);
            }
            self.share
                .clone()
                .router()
                .oneshot(request.body(Body::from(body.to_owned())).unwrap())
                .await
                .unwrap()
        }

        async fn join(&self, name: &str) -> (String, String) {
            let response = self
                .call("POST", "join", None, &json!({ "name": name }).to_string())
                .await;
            assert_eq!(response.status(), StatusCode::OK);
            let person = value(response).await;
            (
                person["key"].as_str().unwrap().into(),
                person["id"].as_str().unwrap().into(),
            )
        }
    }

    async fn value(response: Response) -> Value {
        serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn shared_files_and_direct_files_have_different_audiences() -> Result<()> {
        let hub = Node::new()?;
        let (alice, _) = hub.join("Alice").await;
        let (bob, bob_id) = hub.join("Bob").await;
        let (guest, _) = hub.join("Guest").await;
        let all = hub
            .call("POST", "files?name=shared.txt", Some(&alice), "shared")
            .await;
        assert_eq!(all.status(), StatusCode::CREATED);
        let direct = format!("files?name=direct.txt&recipient={bob_id}");
        assert_eq!(
            hub.call("POST", &direct, Some(&alice), "private")
                .await
                .status(),
            StatusCode::CREATED
        );
        let view = value(hub.call("GET", "state", Some(&bob), "").await).await;
        let seen = view["files"].as_array().unwrap();
        assert_eq!(seen.len(), 2);
        let desktop = hub.share.shared_workspace_files();
        assert_eq!(desktop.len(), 1);
        assert_eq!(desktop[0].name, "shared.txt");
        let name = hub.share.save_shared_workspace_file(&desktop[0].id)?;
        assert_eq!(fs::read(hub.share.inbox.join(name))?, b"shared");
        let private = seen
            .iter()
            .find(|file| file["name"] == "direct.txt")
            .unwrap();
        assert!(hub.share.save_shared_workspace_file(private["id"].as_str().unwrap()).is_err());
        let ticket = format!("files/{}/ticket", private["id"].as_str().unwrap());
        assert_eq!(
            hub.call("POST", &ticket, Some(&guest), "").await.status(),
            StatusCode::NOT_FOUND
        );
        let allowed = value(hub.call("POST", &ticket, Some(&bob), "").await).await;
        let download = format!("save/{}", allowed["ticket"].as_str().unwrap());
        let file = hub.call("GET", &download, None, "").await;
        assert_eq!(
            axum::body::to_bytes(file.into_body(), 300).await?.as_ref(),
            b"private"
        );
        let guest_view = value(hub.call("GET", "state", Some(&guest), "").await).await;
        assert_eq!(guest_view["files"].as_array().unwrap().len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn guests_can_send_directly_to_the_host_before_it_opens_the_workspace() -> Result<()> {
        let hub = Node::new()?;
        let (phone, phone_id) = hub.join("Phone").await;
        let (browser, _) = hub.join("Browser").await;
        let view = value(hub.call("GET", "state", Some(&phone), "").await).await;
        let host_id = view["devices"].as_array().unwrap().iter()
            .find(|device| device["name"] == "Windows host")
            .and_then(|device| device["id"].as_str())
            .expect("The host should already be available for direct sends");
        let direct = format!("files?name=for-host.txt&recipient={host_id}");
        assert_eq!(
            hub.call("POST", &direct, Some(&phone), "direct").await.status(),
            StatusCode::CREATED
        );
        let view = value(hub.call("GET", "state", Some(&browser), "").await).await;
        assert_eq!(view["files"], json!([]));
        assert_eq!(hub.share.host_direct_files()[0].name, "for-host.txt");

        let owner = hub.share.library.read().unwrap().workspace.owner;
        let request = Request::post(format!("{}workspace/join", hub.base))
            .header("Content-Type", "application/json")
            .header("X-Molo-Owner", owner.to_string())
            .header("X-Molo-Member", &phone)
            .body(Body::from(r#"{"name":"Host workspace"}"#))?;
        let joined = value(hub.share.clone().router().oneshot(request).await?).await;
        assert_eq!(joined["id"], host_id);
        let host = joined["key"].as_str().unwrap();
        let view = value(hub.call("GET", "state", Some(host), "").await).await;
        assert_eq!(view["files"][0]["name"], "for-host.txt");
        let reply = format!("files?name=reply.txt&recipient={phone_id}");
        assert_eq!(
            hub.call("POST", &reply, Some(host), "reply").await.status(),
            StatusCode::CREATED
        );
        let view = value(hub.call("GET", "state", Some(&phone), "").await).await;
        assert_eq!(view["files"][0]["name"], "reply.txt");
        Ok(())
    }

    #[tokio::test]
    async fn relays_route_direct_files_across_two_hops_and_record_speed() -> Result<()> {
        let first = Node::new()?;
        let second = Node::new()?;
        let third = Node::new()?;
        let alpha = first.point_to(&second);
        let beta = second.point_to(&third);
        let (sender, _) = first.join("Sender").await;
        let (receiver, id) = third.join("Receiver").await;
        let (other, _) = third.join("Other").await;
        let graph = value(first.call("GET", "graph", None, "").await).await;
        assert_eq!(
            graph["links"][0]["group"]["links"][0]["group"]["devices"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let route = format!("files?name=relayed.txt&recipient={id}&via={alpha},{beta}");
        assert_eq!(
            first
                .call("POST", &route, Some(&sender), "file bytes")
                .await
                .status(),
            StatusCode::CREATED
        );
        let view = value(third.call("GET", "state", Some(&receiver), "").await).await;
        assert_eq!(view["files"][0]["name"], "relayed.txt");
        assert_eq!(view["files"][0]["bytes"], 10);
        let other_view = value(third.call("GET", "state", Some(&other), "").await).await;
        assert_eq!(other_view["files"], json!([]));
        assert!(
            first.share.library.read().unwrap().workspace.relays[&alpha]
                .rate
                .unwrap()
                > 0
        );
        assert!(
            second.share.library.read().unwrap().workspace.relays[&beta]
                .rate
                .unwrap()
                > 0
        );
        Ok(())
    }

    #[tokio::test]
    async fn short_inbox_url_resolves_to_the_original_upload_capability() -> Result<()> {
        let hub = Node::new()?;
        let short = crate::token_alias(hub.share.inbox_token);
        let url = format!("http://192.168.1.3:48732/i/{short}");
        let canonical = format!("/r/{}/", hub.share.inbox_token.simple());
        assert_eq!(crate::local_inbox_link(&url).unwrap().path(), canonical);
        let response = hub
            .share
            .clone()
            .router()
            .oneshot(Request::get(format!("/i/{short}")).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(response.headers()[header::LOCATION], canonical);
        Ok(())
    }
}
