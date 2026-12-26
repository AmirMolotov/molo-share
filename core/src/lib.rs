pub mod discovery;
pub mod optical;
pub mod server;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub id: String,
    pub name: String,
    pub received: u64,
    pub total: Option<u64>,
    pub speed: u64,
    pub complete: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub directory: bool,
    pub video: bool,
    #[serde(default)]
    pub image: bool,
    pub bytes: u64,
}

impl Entry {
    pub fn previewable(&self) -> bool {
        self.video || self.image || is_image(&self.name)
    }
}

pub fn is_image(name: &str) -> bool {
    matches!(
        name.rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .as_deref(),
        Some("jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "avif" | "heic" | "heif")
    )
}

pub fn local_link(value: &str) -> Option<url::Url> {
    local_link_with_alias(value, "/p/", "/s/")
}

pub fn local_inbox_link(value: &str) -> Option<url::Url> {
    local_link_with_alias(value, "/i/", "/r/")
}

pub fn manual_invite(value: &str, password: &str) -> Option<url::Url> {
    let mut link = local_link(value)?;
    link.set_path(&format!("/j/{}", discovery_code(password)?));
    Some(link)
}

fn discovery_code(password: &str) -> Option<String> {
    if password.len() != 12 || !password.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let bits = u64::from_str_radix(password, 16).ok()?;
    Some(
        (0..8)
            .map(|index| char::from(ALPHABET[((bits >> (43 - index * 5)) & 31) as usize]))
            .collect(),
    )
}

fn local_link_with_alias(value: &str, alias: &str, prefix: &str) -> Option<url::Url> {
    let url = url::Url::parse(value).ok()?;
    let Some(short) = url.path().strip_prefix(alias) else {
        return local_token_link(url, prefix);
    };
    let token = token_from_alias(short.strip_suffix('/').unwrap_or(short))?;
    let mut canonical = url;
    canonical.set_path(&format!("{prefix}{}/", token.simple()));
    local_token_link(canonical, prefix)
}

fn token_alias(token: uuid::Uuid) -> String {
    URL_SAFE_NO_PAD.encode(token.as_bytes())
}

fn token_from_alias(code: &str) -> Option<uuid::Uuid> {
    if code.len() != 22 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(code).ok()?;
    uuid::Uuid::from_slice(&bytes).ok()
}

fn local_token_link(url: url::Url, prefix: &str) -> Option<url::Url> {
    let url::Host::Ipv4(ip) = url.host()? else {
        return None;
    };
    (url.scheme() == "http"
        && (ip.is_private() || ip.is_link_local())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url
            .path()
            .strip_prefix(prefix)
            .is_some_and(|id| uuid::Uuid::parse_str(id.trim_end_matches('/')).is_ok()))
    .then_some(url)
}
