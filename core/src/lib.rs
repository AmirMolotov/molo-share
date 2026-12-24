pub mod optical;
pub mod server;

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
    local_token_link(value, "/s/")
}

pub fn local_inbox_link(value: &str) -> Option<url::Url> {
    local_token_link(value, "/r/")
}

fn local_token_link(value: &str, prefix: &str) -> Option<url::Url> {
    let url = url::Url::parse(value).ok()?;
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
