use crate::playback::Playback;
use anyhow::{Context, Result};
use jni::{
    JNIEnv,
    objects::{JObject, JString},
    sys::jstring,
};
use molo_share_core::{
    discovery,
    optical::Broadcast,
    server::{self, Share},
};
use serde_json::{Value, json};
use std::{
    fs::File,
    net::Ipv4Addr,
    path::PathBuf,
    sync::{Arc, Mutex},
};

static SERVER: Mutex<Option<Share>> = Mutex::new(None);
static OUTBOUND: Mutex<Option<Arc<Broadcast>>> = Mutex::new(None);

pub fn transfers() -> Vec<molo_share_core::Transfer> {
    SERVER
        .lock()
        .unwrap()
        .as_ref()
        .map(Share::transfers)
        .unwrap_or_default()
}

pub fn connected_devices() -> Vec<String> {
    SERVER
        .lock()
        .unwrap()
        .as_ref()
        .map(Share::connected_devices)
        .unwrap_or_default()
}

fn server(input: &Value) -> Result<Share> {
    let mut slot = SERVER.lock().unwrap();
    if let Some(share) = slot.as_ref() {
        return Ok(share.clone());
    }
    let inbox = input["inbox"]
        .as_str()
        .context("Android inbox path is missing")?;
    let share = Share::start(PathBuf::from(inbox), 0)?;
    if let Err(error) = share.enable_discovery("Android phone") {
        eprintln!("Molo Share could not advertise on the local network: {error}");
    }
    *slot = Some(share.clone());
    Ok(share)
}

fn address(input: &Value) -> Option<Ipv4Addr> {
    input["ip"].as_str()?.parse().ok()
}

pub fn start_playback() -> Result<Playback> {
    let broadcast = OUTBOUND
        .lock()
        .unwrap()
        .take()
        .context("The QR transfer is unavailable")?;
    let playback = Playback::new(broadcast.clone(), 6)?;
    if let Some(share) = SERVER.lock().unwrap().as_ref() {
        share.set_broadcast(Some(broadcast));
    }
    Ok(playback)
}

pub fn stop_playback() {
    if let Some(share) = SERVER.lock().unwrap().as_ref() {
        share.set_broadcast(None);
    }
}

fn perform(operation: &str, input: Value) -> Result<Value> {
    match operation {
        "wifi_on" => {
            let root = input["root"]
                .as_str()
                .context("Android shared folder is missing")?;
            let ip = address(&input)
                .filter(|ip| ip.is_private() || ip.is_link_local())
                .context("Connect this phone to the same local network as the desktop")?;
            let share = server(&input)?;
            share.set_folder(Some(PathBuf::from(root).as_path()))?;
            let link = share
                .link_at(Some(ip))
                .context("Could not open a local network address")?;
            Ok(json!({"link": link, "password": share.discovery_password()}))
        }
        "wifi_off" => {
            if let Some(share) = SERVER.lock().unwrap().as_ref() {
                share.set_folder(None)?;
            }
            Ok(json!({}))
        }
        "workspace" => {
            let share = server(&input)?;
            let url = share.host_workspace_url().context("Start a sharing party to open its workspaces")?;
            Ok(json!({"url": url}))
        }
        "optical_off" => {
            OUTBOUND.lock().unwrap().take();
            stop_playback();
            Ok(json!({}))
        }
        "inbox" => {
            let share = server(&input)?;
            Ok(json!(server::list(&share.inbox, "")?))
        }
        "discover" => Ok(json!({"sessions": discovery::scan()?})),
        "optical" => {
            let name = input["name"].as_str().context("The file has no name")?;
            let path = input["path"].as_str().context("The file is unavailable")?;
            let frame_bytes = input["frameBytes"]
                .as_u64()
                .context("The QR frame size is missing")?;
            let origin = address(&input).and_then(|ip| server(&input).ok()?.origin_at(Some(ip)));
            let transfer = Broadcast::new(name.into(), File::open(path)?, origin, frame_bytes)?
                .with_host(input["host"].as_str().unwrap_or("Android phone"));
            *OUTBOUND.lock().unwrap() = Some(Arc::new(transfer));
            Ok(json!({}))
        }
        _ => anyhow::bail!("Unknown nearby transfer action"),
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_moloshare_MainActivity_nativePeer(
    mut env: JNIEnv,
    _: JObject,
    operation: JString,
    data: JString,
) -> jstring {
    let output = (|| -> Result<Value> {
        let operation: String = env.get_string(&operation)?.into();
        let data: String = env.get_string(&data)?.into();
        perform(&operation, serde_json::from_str(&data)?)
    })()
    .unwrap_or_else(|error| json!({"error": error.to_string()}));
    env.new_string(output.to_string())
        .map_or(std::ptr::null_mut(), JString::into_raw)
}
