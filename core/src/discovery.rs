use crate::server::Share;
use anyhow::{Context, Result};
use if_addrs::{IfAddr, Ifv4Addr};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    time::{Duration, Instant},
};
use uuid::Uuid;

const PORT: u16 = 48732;
const PROBE: &str = "MOLO-SHARE DISCOVER 1 ";
const RESPONSE: &str = "MOLO-SHARE SESSION 1 ";
const SCAN_TIME: Duration = Duration::from_millis(1400);

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Session {
    pub address: SocketAddrV4,
    pub name: String,
}

fn local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

fn interfaces() -> io::Result<Vec<Ifv4Addr>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .filter(|interface| {
            !cfg!(target_os = "android")
                || ["wlan", "swlan", "ap", "eth"]
                    .iter()
                    .any(|prefix| interface.name.starts_with(prefix))
        })
        .filter_map(|interface| match interface.addr {
            IfAddr::V4(address) if local(address.ip) => Some(address),
            _ => None,
        })
        .collect())
}

pub(crate) fn serve(share: Share, name: &'static str) -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
    std::thread::Builder::new()
        .name("molo-discovery".into())
        .spawn(move || {
            let mut buffer = [0; 65_507];
            loop {
                let (size, peer) = match socket.recv_from(&mut buffer) {
                    Ok(packet) => packet,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        eprintln!("Molo Share discovery stopped: {error}");
                        break;
                    }
                };
                let SocketAddr::V4(peer) = peer else { continue };
                if !local(*peer.ip()) {
                    continue;
                }
                let Some(nonce) = std::str::from_utf8(&buffer[..size])
                    .ok()
                    .and_then(|probe| probe.strip_prefix(PROBE))
                    .filter(|nonce| nonce.len() == 32 && Uuid::parse_str(nonce).is_ok())
                else {
                    continue;
                };
                if share.is_discoverable() {
                    let reply = format!("{RESPONSE}{nonce} {} {name}", share.port);
                    let _ = socket.send_to(reply.as_bytes(), peer);
                }
            }
        })?;
    Ok(())
}

pub fn scan() -> Result<Vec<Session>> {
    let interfaces = interfaces()?;
    let own_ips: BTreeSet<_> = interfaces.iter().map(|address| address.ip).collect();
    let broadcasts: BTreeSet<_> = interfaces
        .iter()
        .filter_map(|address| address.broadcast)
        .collect();
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    let nonce = Uuid::new_v4().simple().to_string();
    let probe = format!("{PROBE}{nonce}");
    let expected = format!("{RESPONSE}{nonce} ");
    let mut sent = false;
    for broadcast in broadcasts {
        sent |= socket.send_to(probe.as_bytes(), (broadcast, PORT)).is_ok();
    }
    anyhow::ensure!(sent, "Connect to a local network to scan for shares");

    let mut sessions = BTreeMap::new();
    let mut buffer = [0; 65_507];
    let deadline = Instant::now() + SCAN_TIME;
    while let Some(remaining) = deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
    {
        socket.set_read_timeout(Some(remaining))?;
        let (size, peer) = match socket.recv_from(&mut buffer) {
            Ok(packet) => packet,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(error) => return Err(error).context("Could not scan the local network"),
        };
        let SocketAddr::V4(peer) = peer else { continue };
        let ip = *peer.ip();
        if peer.port() != PORT || !local(ip) || own_ips.contains(&ip) {
            continue;
        }
        let Some((port, name)) = std::str::from_utf8(&buffer[..size])
            .ok()
            .and_then(|reply| reply.strip_prefix(&expected))
            .and_then(|reply| reply.split_once(' '))
        else {
            continue;
        };
        let (Ok(port @ 1..=u16::MAX), Some(name)) =
            (port.parse::<u16>(), crate::server::device_label(name))
        else {
            continue;
        };
        let address = SocketAddrV4::new(ip, port);
        sessions.insert(address, Session { address, name });
        if sessions.len() >= 32 {
            break;
        }
    }
    Ok(sessions.into_values().collect())
}
