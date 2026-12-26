import { amount, byId, button, download, note, previewSaved, readSetting, restoreSaved, saveSetting, setRegistration, upload } from "./transfers.js";
import { openViewer, videoThumbnail } from "./media.js";
import { drawCode, offerScanAction, scanQr, setupOptical } from "./optical-0229.js";
import { setupNearby } from "./nearby-0229.js";
import { setupWorkspace } from "./workspace-0233.js";
import { browserRemoteAvailable, startBrowserRemote } from "./remote-0230.js";

const icons = {
  share: "M3 8h17m-4-4 4 4-4 4M21 16H4m4-4-4 4 4 4",
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  qr: "M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h3m4 0v3m-7 0v4h4m3-1v1",
  nearby: "M2 8a16 16 0 0 1 20 0M5 12a11 11 0 0 1 14 0m-11 4a6 6 0 0 1 8 0m-4 4h.01",
  settings: "M5 4v7m0 4v5m7-16v3m0 4v9m7-16v10m0 4v2M2 11h6m1-4h6m1 7h6",
  back: "M15 5l-7 7 7 7",
  refresh: "M20 6v5h-5m5 0a8 8 0 1 0-2 7",
  scan: "M8 3H3v5m13-5h5v5M3 16v5h5m8 0h5v-5M7 12h10",
  upload: "M12 16V4m-5 5 5-5 5 5M4 16v4h16v-4",
  download: "M12 4v12m-5-5 5 5 5-5M4 17v3h16v-3",
  file: "M6 3h8l4 4v14H6zM14 3v5h4",
  photo: "M3 4h18v16H3zM3 16l5-4 4 4 4-6 5 6M8 8h.01",
  video: "M3 5h18v14H3zM10 9l5 3-5 3z",
  play: "M8 5l11 7-11 7z",
  pause: "M9 5v14m6-14v14",
  expand: "M8 3H3v5m13-5h5v5M3 16v5h5m8 0h5v-5",
  rewind: "M11 6l-8 6 8 6zM21 6l-8 6 8 6z",
  forward: "M3 6l8 6-8 6zM13 6l8 6-8 6z",
  close: "M6 6l12 12M18 6 6 18",
  chevron: "M6 9l6 6 6-6",
};
function glyph(name) {
  const uri = "http://www.w3.org/2000/svg";
  const root = document.createElementNS(uri, "svg"), path = document.createElementNS(uri, "path");
  root.setAttribute("viewBox", "0 0 24 24");
  root.setAttribute("aria-hidden", "true");
  root.setAttribute("fill", "none");
  root.setAttribute("stroke", "currentColor");
  root.setAttribute("stroke-width", "1.7");
  root.setAttribute("stroke-linecap", "round");
  root.setAttribute("stroke-linejoin", "round");
  path.setAttribute("d", icons[name]);
  root.append(path);
  return root;
}
for (const node of document.querySelectorAll("[data-icon]")) node.append(glyph(node.dataset.icon));
document.addEventListener("molo-icon", event => event.target.replaceChildren(glyph(event.detail)));

const pairStatus = byId("pair-status"), fileStatus = byId("file-status"), items = byId("items");
const workspace = byId("workspace"), alphabet = byId("alphabet"), fileJump = byId("file-jump");
const activityToggle = byId("toggle-activity"), activityList = byId("activity"), activityCount = byId("activity-count");
activityToggle.onclick = () => {
  activityToggle.setAttribute("aria-expanded", String(activityToggle.getAttribute("aria-expanded") === "false"));
};
new MutationObserver(() => {
  const count = activityList.childElementCount;
  activityCount.hidden = count === 0;
  activityCount.textContent = count;
  activityCount.setAttribute("aria-label", count === 1 ? "1 transfer" : `${count} transfers`);
}).observe(activityList, { childList: true });
const collation = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
const pairKey = "molo-pair";
let deviceId = readSetting("molo-browser-id", "");
if (!/^[\da-f]{32}$/.test(deviceId)) {
  deviceId = Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
  saveSetting("molo-browser-id", deviceId);
}
const deviceName = /iPhone/.test(navigator.userAgent) ? "iPhone browser"
  : /iPad/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)
    ? "iPad browser" : /Android/.test(navigator.userAgent) ? "Android browser" : "Web app";
const presenceHeaders = { "X-Molo-Device": deviceId, "X-Molo-Device-Name": deviceName };
const launchParams = new URLSearchParams(location.search);
const launchFragment = new URLSearchParams(location.hash.slice(1));
const remoteLanding = launchParams.get("remote") === "1";
const embeddedWorkspace = launchParams.get("embedded") === "1";
document.body.classList.toggle("embedded-workspace", embeddedWorkspace);
const currentWorkspace = setupWorkspace(launchFragment.get("name") || deviceName, deviceId,
  location.hostname === "127.0.0.1" ? launchFragment.get("owner") : null,
  launchFragment.get("member"),
  async (message, id, party) => {
    if (id) directNotice(message, id, party);
    else if (visibleTab !== "party-workspace") toast(message);
    if (!id || embeddedWorkspace) return;
    if (window.Notification?.permission !== "granted" || !navigator.serviceWorker) return;
    const registration = await navigator.serviceWorker.getRegistration("/app/");
    await registration?.showNotification("Direct file received", { body: message, tag: id, data: { id, party } });
  });
let target, folder = "", rootName = "Shared files", revision, folderStamp, entries = [], requestId = 0;
let watchRunning = false, loading = false;
let viewObserver, coverGeneration = 0;
let visibleTab = "files", qrKind, partyQrAvailable = false;

const qrOptions = byId("generate-options");
byId("generate-qr").onclick = () => {
  qrOptions.showModal();
  byId("generate-qr").setAttribute("aria-pressed", "true");
};
byId("generate-close").onclick = () => qrOptions.close();
qrOptions.addEventListener("close", () => {
  byId("generate-qr").setAttribute("aria-pressed", String(visibleTab === "optical"));
});
function updateQrPanels() {
  for (const panel of document.querySelectorAll("[data-qr-panel]")) {
    panel.hidden = panel.dataset.qrPanel !== qrKind || (qrKind === "party" && !partyQrAvailable);
  }
  qrOptions.querySelector('[data-generate="party"]').disabled = !partyQrAvailable;
}
for (const choice of qrOptions.querySelectorAll("[data-generate]")) choice.onclick = () => {
  qrKind = choice.dataset.generate;
  updateQrPanels();
  showTab("optical");
  qrOptions.close();
};
updateQrPanels();

function showTab(tab) {
  visibleTab = tab;
  byId("generate-qr").setAttribute("aria-pressed", String(tab === "optical" || qrOptions.open));
  for (const section of document.querySelectorAll("main > .page")) section.hidden = section.id !== tab;
  for (const button of document.querySelectorAll("[data-tab]")) {
    if (button.dataset.tab === tab) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  if (tab === "party-workspace") currentWorkspace.enter();
  workspace.scrollTop = 0;
}
for (const tab of document.querySelectorAll("[data-tab]")) tab.onclick = () => showTab(tab.dataset.tab);
byId("open-invite").onclick = () => {
  showTab("nearby");
  byId("pair-link").focus();
};
byId("party-details").onclick = () => {
  showTab("nearby");
  byId("share-link").focus();
};
byId("open-party-files").onclick = () => showTab("party-workspace");

function isPrivate(host) {
  const octets = host.split(".");
  if (octets.length !== 4 || octets.some(value => !/^\d{1,3}$/.test(value) || Number(value) > 255)) return false;
  const [a, b] = octets.map(Number);
  return a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 169 && b === 254);
}
function parseLink(value, allowManualInvite = false) {
  try {
    const text = value.trim();
    const address = /^\d{1,3}(?:\.\d{1,3}){3}(?=[:/])/.test(text) ? "http://" + text : text;
    const url = new URL(address, location.origin);
    const short = /^\/([ip])\/([\w-]{21}[AQgw])\/?$/.exec(url.pathname);
    if (short) {
      const bytes = atob(short[2].replaceAll("-", "+").replaceAll("_", "/"));
      const token = Array.from(bytes, c => c.charCodeAt(0).toString(16).padStart(2, "0")).join("");
      url.pathname = (short[1] === "p" ? "/s/" : "/r/") + token + "/";
    }
    const canonical = /^\/[sr]\/(?:[a-f\d]{32}|[a-f\d]{8}(?:-[a-f\d]{4}){3}-[a-f\d]{12})\/?$/i.test(url.pathname);
    const manual = allowManualInvite && /^\/j\/[\w-]{8}\/?$/.test(url.pathname);
    if ((!canonical && !manual)
        || !["http:", "https:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) return null;
    if (url.origin !== location.origin && !isPrivate(url.hostname)) return null;
    url.pathname = url.pathname.replace(/\/?$/, "/");
    return url;
  } catch { return null; }
}
function inviteLink(base) {
  const token = /^\/s\/([a-f\d-]+)\/$/i.exec(base.pathname)?.[1];
  if (!token) return base;
  const bytes = token.replaceAll("-", "").match(/../g).map(pair => String.fromCharCode(parseInt(pair, 16)));
  const code = btoa(bytes.join("")).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
  return new URL("/p/" + code, base);
}
function resolveRepair(value) {
  const link = parseLink(value);
  if (!link || !link.pathname.startsWith("/s/")) return null;
  if (link.origin === location.origin) return link;
  // A trusted HTTPS proxy can expose the same desktop share and repair routes.
  return location.protocol === "https:" ? new URL(link.pathname, location.origin) : null;
}
const endpoint = (path, values = {}, base = target) => {
  const url = new URL(path, base);
  url.search = new URLSearchParams(values).toString();
  return url.href;
};
const fileURL = (path, save, base = target, rev = revision) =>
  endpoint("file", { path, download: save, ...(rev === undefined ? {} : { revision: rev }) }, base);
function connection(connected, message) {
  const indicator = byId("connection");
  const inParty = target?.pathname.startsWith("/s/");
  const status = connected && inParty ? "Party · " + rootName : message;
  if (indicator.textContent !== status) indicator.textContent = status;
  indicator.dataset.connected = String(connected);
  indicator.title = status;
  byId("party-welcome").hidden = Boolean(target);
  byId("party-bar").hidden = !inParty;
  byId("party-guests").hidden = !inParty;
  byId("library").hidden = !target;
  byId("send").hidden = !connected;
  byId("send-label").textContent = inParty ? "Share files" : "Send to inbox";
  byId("disconnect").hidden = !target;
  byId("refresh").hidden = byId("download-folder").hidden = !connected || target.pathname.startsWith("/r/");
}

function showGuestCount(count) {
  byId("party-guests").textContent = Number.isInteger(count) && count > 0
    ? count === 1 ? "1 guest device connected" : `${count} guest devices connected`
    : "Connected to the host";
}

async function connect(value, navigate = true) {
  let link = parseLink(value, navigate);
  if (!link) throw new Error("Use a pairing or inbox link from a Molo Share device on your network.");
  if (link.pathname.startsWith("/j/")) {
    location.assign(link);
    return;
  }
  if (link.origin !== location.origin) {
    if (location.protocol === "https:") {
      const local = new URL(link.pathname, location.origin);
      const check = await fetch(link.pathname.startsWith("/r/") ? local : new URL("library", local), { cache: "no-store" }).catch(() => null);
      if (check?.ok) link = local;
    }
    if (link.origin !== location.origin) {
      if (navigate) location.assign(link);
      else throw new Error("Use that device’s pairing link in Safari.");
      return;
    }
  }
  if (link.pathname.startsWith("/r/")) {
    const check = await fetch(link, { cache: "no-store" });
    if (!check.ok) throw new Error("That inbox link has expired. Copy a current link from the device.");
    requestId++;
    target = link;
    loading = false;
    clearGallery();
    byId("folder").textContent = "Send to inbox";
    note(fileStatus, "Choose files to send to the connected device.");
  } else {
    const info = await library(link);
    target = link;
    showGuestCount(info.guest_devices);
    rootName = info.name;
    revision = info.revision;
    try { await load("", { strict: true }); }
    catch (error) {
      leave();
      byId("pair-link").value = value;
      throw error;
    }
  }
  saveSetting(pairKey, link.pathname);
  currentWorkspace.remember(link);
  currentWorkspace.enter();
  history.replaceState(null, "", "/app/");
  const invite = inviteLink(link);
  byId("pair-link").value = invite.href;
  byId("disconnect").hidden = byId("share-link").hidden = false;
  byId("join").hidden = byId("pair-link").readOnly = true;
  const inParty = link.pathname.startsWith("/s/");
  byId("party-qr-heading").textContent = inParty ? "Party invite" : "Inbox QR";
  byId("visible-invite-link").textContent = inParty && invite.protocol === "http:"
    ? invite.host + invite.pathname : invite.href;
  byId("visible-invite-link").href = invite.href;
  byId("invite-heading").textContent = inParty ? "Your party invite" : "Inbox connection";
  byId("share-link").lastChild.textContent = inParty ? "Share invite" : "Share inbox link";
  partyQrAvailable = true;
  try { drawCode(byId("pair-code"), link.href); }
  catch { partyQrAvailable = false; }
  updateQrPanels();
  connection(true, "Device connected");
  note(pairStatus, inParty ? "You joined the party." : "Inbox connected.");
  showTab("files");
  if (navigate) byId("folder").focus();
}
async function library(base, path) {
  const url = endpoint("library", path === undefined ? {} : { path }, base);
  const response = await fetch(url, { cache: "no-store", headers: presenceHeaders });
  if (response.status === 404) throw new Error("This party invite has expired. Ask the host for a new invite.", { cause: 404 });
  if (!response.ok) throw new Error("The shared folder is unavailable.");
  return response.json();
}
byId("pair-form").onsubmit = async event => {
  event.preventDefault();
  const join = byId("join");
  if (join.hidden || join.disabled) return;
  join.disabled = true;
  note(pairStatus, "Connecting…");
  try { await connect(byId("pair-link").value); }
  catch (error) { note(pairStatus, error.message, true); }
  finally { join.disabled = false; }
};
byId("share-link").onclick = async () => {
  try {
    const invite = inviteLink(target);
    if (navigator.share) await navigator.share({ title: "Molo Share", url: invite.href });
    else if (navigator.clipboard) { await navigator.clipboard.writeText(invite.href); toast("Invite link copied."); }
    else {
      byId("pair-link").focus();
      byId("pair-link").select();
      toast("Copy the selected link.");
    }
  } catch (error) { if (error.name !== "AbortError") note(pairStatus, error.message, true); }
};
let toastTimer;
function toast(message) {
  const output = byId("app-toast");
  clearTimeout(toastTimer);
  output.textContent = message;
  output.hidden = false;
  toastTimer = setTimeout(() => { output.hidden = true; }, 2500);
}
function directNotice(message, id, party) {
  const alert = byId("direct-alert");
  byId("direct-message").textContent = message;
  byId("direct-view").onclick = () => openDirectNotice(id, party);
  alert.hidden = false;
}
function openDirectNotice(id, party) {
  if (!id || target?.pathname !== party) return;
  byId("direct-alert").hidden = true;
  showTab("party-workspace");
  currentWorkspace.openDirect(id);
}
byId("direct-dismiss").onclick = () => { byId("direct-alert").hidden = true; };
function leave(message = "", error = false) {
  requestId++;
  saveSetting(pairKey, "");
  target = revision = folderStamp = undefined;
  currentWorkspace.remember(undefined);
  byId("direct-alert").hidden = true;
  folder = "";
  loading = false;
  const viewer = byId("viewer");
  if (viewer.open) viewer.close();
  clearGallery();
  connection(false, "Disconnected");
  byId("disconnect").hidden = byId("share-link").hidden = true;
  partyQrAvailable = false;
  updateQrPanels();
  byId("join").hidden = byId("pair-link").readOnly = false;
  byId("pair-link").value = "";
  byId("folder").textContent = "Shared files";
  byId("invite-heading").textContent = "Join a nearby party";
  note(pairStatus, message, error);
  note(fileStatus, message, error);
}
byId("disconnect").onclick = () => {
  leave(target?.pathname.startsWith("/s/") ? "You left the party." : "Inbox disconnected.");
  showTab("files");
  byId("open-invite").focus();
};
byId("upload").onchange = async event => {
  const selected = Array.from(event.target.files);
  event.target.value = "";
  if (!target || !selected.length) return;
  if (target.pathname.startsWith("/s/")) {
    try { await currentWorkspace.shareFiles(selected); }
    catch (error) { note(fileStatus, error.message, true); }
  } else {
    for (const file of selected) upload(file, target);
  }
};
function clearGallery() {
  coverGeneration++;
  viewObserver?.disconnect();
  items.replaceChildren();
  entries = [];
  fileJump.hidden = true;
  byId("up").hidden = true;
  byId("file-count").textContent = "";
}
async function load(path, { quiet = false, focusHeading = false, strict = false } = {}) {
  if (!target) return;
  const id = ++requestId, base = target;
  loading = true;
  if (!quiet) note(fileStatus, "Loading files…");
  try {
    const query = revision === undefined ? { path } : { path, revision };
    const response = await fetch(endpoint("files", query, base), { cache: "no-store" });
    if (!response.ok) throw new Error("This folder is unavailable. Go up a folder or refresh.");
    const data = await response.json();
    if (id !== requestId) return;
    if (!Array.isArray(data)) throw new Error("The sharing device returned an unreadable folder.");
    const currentRevision = response.headers.get("x-molo-revision");
    revision = currentRevision === null ? undefined : Number(currentRevision);
    folderStamp = response.headers.get("x-molo-folder-stamp");
    folder = path;
    const refresh = byId("refresh");
    byId("folder").textContent = path ? path.split("/").at(-1) : rootName;
    byId("up").hidden = !path;
    refresh.hidden = false;
    refresh.disabled = false;
    entries = data.sort((a, b) => collation.compare(a.name, b.name));
    renderGrid(base, revision, quiet);
    byId("file-count").textContent = data.length + (data.length === 1 ? " item" : " items");
    note(fileStatus, data.length ? "" : "This folder is empty.");
    connection(true, "Device connected");
    if (!quiet) workspace.scrollTop = 0;
    if (focusHeading) byId("folder").focus();
  } catch (error) {
    if (id !== requestId) return;
    const message = error.message.startsWith("This ") ? error.message : "Could not load this folder. Check Wi-Fi and refresh.";
    if (strict) throw new Error(message);
    if (!quiet) note(fileStatus, message, true);
  } finally {
    if (id === requestId) loading = false;
  }
}
byId("up").onclick = () => load(folder.split("/").slice(0, -1).join("/"), { focusHeading: true });
byId("refresh").onclick = () => load(folder);
byId("download-folder").onclick = () => downloadFolder(folder, byId("folder").textContent, target, revision);
function downloadFolder(path, name, base, rev) {
  download({ name: name + ".zip" }, fileURL(path, true, base, rev), openSaved);
}
async function watch() {
  if (!target || target.pathname.startsWith("/r/") || document.hidden || watchRunning) return;
  const base = target, path = folder, id = requestId;
  watchRunning = true;
  try {
    const info = await library(base, !loading && !byId("files").hidden ? path : undefined);
    if (base !== target) return;
    showGuestCount(info.guest_devices);
    if (revision !== info.revision) {
      rootName = info.name;
      revision = info.revision;
      const viewer = byId("viewer");
      if (viewer.open) viewer.close();
      folder = "";
      folderStamp = undefined;
      clearGallery();
      await load("");
    } else {
      connection(true, "Device connected");
      if (!loading && id === requestId && info.directory) {
        if (typeof info.directory.stamp === "string" && info.directory.stamp !== folderStamp) await load(path, { quiet: true });
        else if (info.directory.stamp === null && path) await load("");
      }
    }
  } catch (error) {
    if (base === target && error.cause === 404) {
      leave("This party has ended. Ask the host for a new invite.", true);
    } else if (base === target) {
      connection(false, "Reconnecting");
      byId("party-guests").textContent = "Trying to reconnect to the host";
    }
  } finally { watchRunning = false; }
}
setInterval(watch, 3000);
document.addEventListener("visibilitychange", watch);

function media(entry, base = target, rev = revision) {
  return {
    name: entry.name, video: entry.video,
    src: fileURL(entry.path, false, base, rev),
    download: fileURL(entry.path, true, base, rev),
    frame: at => endpoint("thumbnail", { path: entry.path, at, ...(rev === undefined ? {} : { revision: rev }) }, base),
  };
}
const photos = /\.(jpe?g|png|gif|webp|bmp|avif|heic|heif)$/i;
const videos = /\.(mp4|m4v|mov|webm|mkv|avi|mpeg|mpg|ogv)$/i;
const isPhoto = entry => !entry.directory && !entry.video && (entry.image || photos.test(entry.name));
const initial = name => /^[a-z]/i.test(name.trim()) ? name.trim()[0].toUpperCase() : "#";
function selected(entry, base, rev) {
  if (entry.directory) return load(entry.path, { focusHeading: true });
  if (entry.video) return openViewer([media(entry, base, rev)], 0);
  if (isPhoto(entry)) {
    const gallery = entries.filter(isPhoto);
    const at = gallery.indexOf(entry);
    if (at >= 0) openViewer(gallery.map(item => media(item, base, rev)), at);
    return;
  }
  location.assign(fileURL(entry.path, true, base, rev));
}
function thumbnail(element, src, fallback) {
  const image = new Image();
  image.alt = "";
  image.decoding = "async";
  image.onload = () => element.prepend(image);
  image.onerror = fallback || null;
  image.src = src;
}
function coverFromVideo(element, entry, base, rev, id, alternative) {
  const values = { path: entry.path, ...(rev === undefined ? {} : { revision: rev }) };
  thumbnail(element, endpoint("thumbnail", values, base), async () => {
    if (id !== coverGeneration) return;
    const image = await videoThumbnail(fileURL(entry.path, false, base, rev));
    if (id !== coverGeneration) return;
    if (image) thumbnail(element, image);
    else alternative?.();
  });
}
function cover(element, entry, base, rev, id) {
  const query = { path: entry.path, ...(rev === undefined ? {} : { revision: rev }) };
  if (entry.video) coverFromVideo(element, entry, base, rev, id);
  else if (isPhoto(entry)) {
    const original = () => {
      if (id === coverGeneration) thumbnail(element, fileURL(entry.path, false, base, rev));
    };
    thumbnail(element, endpoint("thumbnail", query, base), original);
  } else if (entry.directory) {
    fetch(endpoint("files", query, base), { cache: "no-store" }).then(response => response.ok ? response.json() : [])
      .then(children => {
        if (id !== coverGeneration) return;
        const video = children.find(child => !child.directory && child.video), photo = children.find(isPhoto);
        const still = photo ? () => thumbnail(element, fileURL(photo.path, false, base, rev)) : undefined;
        if (video) coverFromVideo(element, video, base, rev, id, still);
        else still?.();
      }).catch(() => {});
  }
}
function renderGrid(base, rev, preserveFocus) {
  const id = ++coverGeneration;
  viewObserver?.disconnect();
  const targets = new Map(), pending = new Map();
  viewObserver = new IntersectionObserver(records => {
    for (const record of records) if (record.isIntersecting) {
      viewObserver.unobserve(record.target);
      const entry = pending.get(record.target);
      pending.delete(record.target);
      if (entry && id === coverGeneration) cover(record.target, entry, base, rev, id);
    }
  }, { root: workspace, rootMargin: "200px" });
  const grid = document.createDocumentFragment();
  const focused = preserveFocus && items.contains(document.activeElement) ? document.activeElement : null;
  let nextFocus;
  for (const entry of entries) {
    const row = document.createElement("li"), caption = document.createElement("div");
    const info = document.createElement("div"), name = document.createElement("strong"), size = document.createElement("small");
    row.className = "tile";
    caption.className = "tile-caption";
    name.textContent = name.title = entry.name;
    size.textContent = entry.directory ? "Folder" : amount(entry.bytes);
    info.append(name, size);
    caption.append(info);
    const tile = button("", () => selected(entry, base, rev));
    tile.className = "cover";
    tile.dataset.path = entry.path;
    const kind = entry.directory ? "folder" : entry.video ? "video" : isPhoto(entry) ? "photo" : "file";
    tile.dataset.kind = kind;
    tile.setAttribute("aria-label", (entry.directory ? "Open folder " : entry.video ? "Play " : "Open ") + entry.name);
    if (entry.video || entry.directory) {
      const marker = document.createElement("span");
      marker.className = "overlay";
      marker.append(glyph(entry.video ? "play" : "folder"));
      tile.append(marker);
    } else tile.append(glyph(kind));
    row.append(tile, caption);
    const save = button("", () => {
      if (entry.directory) downloadFolder(entry.path, entry.name, base, rev);
      else download(entry, fileURL(entry.path, true, base, rev), openSaved);
    });
    save.className = "icon";
    save.dataset.path = entry.path;
    save.setAttribute("aria-label", entry.directory ? `Download folder ${entry.name} as ZIP` : `Download ${entry.name}`);
    save.append(glyph("download"));
    caption.append(save);
    if (focused?.dataset.path === entry.path) nextFocus = focused.classList.contains("cover") ? tile : save;
    const letter = initial(entry.name);
    if (!targets.has(letter)) targets.set(letter, tile);
    pending.set(tile, entry);
    grid.append(row);
  }
  items.replaceChildren(grid);
  for (const tile of pending.keys()) if (tile.dataset.kind !== "file") viewObserver.observe(tile);
  renderAlphabet(targets);
  if (focused) (nextFocus ?? byId("folder")).focus({ preventScroll: true });
}
function renderAlphabet(targets) {
  alphabet.replaceChildren(new Option("Jump to…", ""), ...Array.from(targets.keys(), letter => new Option(letter, letter)));
  fileJump.hidden = targets.size < 2;
  alphabet.onchange = () => {
    targets.get(alphabet.value)?.focus();
    alphabet.value = "";
  };
}

async function openSaved(record, file) {
  const ext = record.name.split(".").at(-1)?.toLowerCase();
  const kinds = { jpg: "image/jpeg", jpeg: "image/jpeg", png: "image/png", gif: "image/gif", webp: "image/webp",
    avif: "image/avif", heic: "image/heic", heif: "image/heif", bmp: "image/bmp", mp4: "video/mp4",
    m4v: "video/mp4", mov: "video/quicktime", mkv: "video/x-matroska", webm: "video/webm",
    pdf: "application/pdf", txt: "text/plain", mp3: "audio/mpeg" };
  const type = kinds[ext] || "application/octet-stream";
  const url = URL.createObjectURL(new File([file], record.name, { type }));
  if (photos.test(record.name) || videos.test(record.name)) {
    openViewer([{ name: record.name, src: url, video: videos.test(record.name) }], 0, () => URL.revokeObjectURL(url));
  } else {
    const link = document.createElement("a");
    link.href = url;
    link.download = record.name;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  }
}
const optical = setupOptical(resolveRepair, openSaved);
const acceptNearby = setupNearby(openSaved, () => showTab("nearby"));
const scanFromDesktop = launchParams.get("scan") === "1";
const desktopScannerToken = scanFromDesktop && location.hostname === "127.0.0.1"
  ? launchFragment.get("desktop")
  : null;

async function openRemoteControl(code) {
  const response = await fetch("/app/desktop-scan", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Molo-Scan": desktopScannerToken },
    body: JSON.stringify(code),
    signal: AbortSignal.timeout(6000),
  });
  if (!response.ok) throw new Error(await response.text());
  note(byId("pair-status"), "Continue in the Molo Share desktop app.");
  showTab("nearby");
  return true;
}

function openScanner(options = {}) {
  byId("scan-qr").setAttribute("aria-pressed", "true");
  scanQr(async value => {
    if (value.startsWith("MOLOSTART:") || value.startsWith("MOLO1:")) {
      return optical.scan(value);
    }
    if (optical.receiving()) return false;
    const link = parseLink(value);
    if (link) {
      const inbox = link.pathname.startsWith("/r/");
      offerScanAction(inbox ? "Open this device’s inbox?" : "Join this sharing party?",
        inbox ? "Open inbox" : "Join party", async () => {
          await connect(link.href);
          return true;
        });
    } else if (value.startsWith("MOLODESK:") && desktopScannerToken) {
      offerScanAction("Open Remote Control for this PC?", "Open Remote Control", () => openRemoteControl(value));
    } else if (value.startsWith("MOLODESK:") && browserRemoteAvailable()) {
      offerScanAction("Control this Windows PC in the browser?", "Control in browser", () => {
        byId("scanner").close();
        return startBrowserRemote(value);
      });
    } else if (value.startsWith("MOLOPEER:") && acceptNearby) {
      offerScanAction("Use this nearby connection code?", "Use connection code", async () => {
        await acceptNearby(value);
        showTab("nearby");
        return true;
      });
    } else {
      note(byId("scan-status"), value.startsWith("MOLODESK:") ? "Open Scan QR in the Molo Share Windows or Android app to use this code."
        : value.startsWith("MOLOPEER:") ? "Direct browser connections require a secure address and local storage."
        : "Point the camera at a Molo Share QR.");
    }
    return false;
  }, optical.stop, options);
}
byId("scan-qr").onclick = openScanner;
byId("scanner").addEventListener("close", () => byId("scan-qr").setAttribute("aria-pressed", "false"));
if (scanFromDesktop) {
  history.replaceState(null, "", "/app/");
  if (desktopScannerToken && window.chrome?.webview) {
    const scanner = byId("scanner");
    const close = () => window.chrome.webview.postMessage("close-scanner");
    document.documentElement.classList.add("embedded-scanner");
    byId("scan-close").addEventListener("click", close);
    scanner.addEventListener("cancel", close);
    scanner.addEventListener("close", () => document.documentElement.classList.remove("embedded-scanner"));
  }
  openScanner({ camera: launchFragment.get("camera"), photo: launchFragment.get("photo") === "1" });
}
if (remoteLanding) {
  const dialog = byId("remote-link-dialog");
  const code = launchFragment.get("code") || "";
  const open = byId("remote-link-open");
  const browser = byId("remote-link-browser");
  const status = byId("remote-link-status");
  history.replaceState(null, "", "/app/");
  try {
    if (!code.startsWith("MOLODESK:") || code.length > 512) throw new Error();
    const pairing = JSON.parse(code.slice(9));
    if (!/^(?:[0-9]{1,3}\.){3}[0-9]{1,3}$/.test(pairing.host) || pairing.port !== 48733 ||
        !/^[0-9a-f]{64}$/.test(pairing.pin) || !/^[0-9a-f]{48}$/.test(pairing.token)) throw new Error();
    open.href = "moloshare://remote?" + new URLSearchParams({ code });
    open.textContent = "Open in Molo Share";
    open.classList.remove("primary");
    if (browserRemoteAvailable()) {
      browser.hidden = false;
      browser.onclick = () => {
        dialog.close();
        startBrowserRemote(code);
      };
    } else {
      status.textContent = "Browser control requires trusted HTTPS, or Molo Share running on the Windows PC you’re controlling from.";
      const link = (origin, id) => {
        const anchor = byId(id);
        anchor.href = origin + "/app/?remote=1#" + new URLSearchParams({ code });
        anchor.hidden = false;
      };
      link("https://" + location.hostname, "remote-link-https");
      if (/Windows/.test(navigator.userAgent)) link("http://127.0.0.1:48732", "remote-link-local");
    }
  } catch {
    open.hidden = true;
    status.textContent = "This Remote Control link is invalid.";
  }
  byId("remote-link-close").onclick = () => dialog.close();
  dialog.showModal();
}
restoreSaved(openSaved);

const theme = byId("theme");
const desktopTheme = desktopScannerToken && launchFragment.get("theme");
function applyTheme(value) {
  if (value === "system") document.documentElement.removeAttribute("data-theme");
  else document.documentElement.dataset.theme = value;
  const dark = value === "dark" || (value === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  document.querySelector('meta[name="theme-color"]').content = dark ? "#17141e" : "#eeedf8";
}
theme.value = ["dark", "light"].includes(desktopTheme) ? desktopTheme : readSetting("molo-theme", "system");
applyTheme(theme.value || "system");
theme.onchange = () => { saveSetting("molo-theme", theme.value); applyTheme(theme.value); };
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => applyTheme(theme.value));
byId("secure-note").hidden = window.isSecureContext;
byId("install").hidden = !/iPhone/.test(navigator.userAgent) || matchMedia("(display-mode: standalone)").matches || Boolean(navigator.standalone);

const requestedFile = new URLSearchParams(location.hash.slice(1)).get("file");
if (requestedFile) previewSaved(requestedFile, openSaved).catch(() => {});
if ("serviceWorker" in navigator && window.isSecureContext) {
  navigator.serviceWorker.register("/app/sw.js").then(registration => {
    setRegistration(registration);
    if (window.Notification) {
      const control = byId("notifications");
      control.hidden = false;
      control.disabled = Notification.permission === "granted";
      control.textContent = control.disabled ? "Notifications enabled" : "Enable notifications";
      control.onclick = async () => {
        const result = await Notification.requestPermission();
        if (result === "granted") { control.disabled = true; control.textContent = "Notifications enabled"; }
      };
    }
  }).catch(() => {});
  navigator.serviceWorker.addEventListener("message", event => {
    if (event.data?.type === "open-file") previewSaved(event.data.id, openSaved).catch(() => {});
    if (event.data?.type === "open-direct") {
      const { id, party } = event.data;
      if (target?.pathname === party) openDirectNotice(id, party);
      else if (!target) connect(location.origin + party, false).then(() => openDirectNotice(id, party)).catch(() => {});
    }
  });
}
const directFile = launchFragment.get("direct-file");
const directParty = directFile && launchFragment.get("party");
const first = remoteLanding ? null
  : parseLink(location.origin + (directParty || location.pathname)) ?? parseLink(readSetting(pairKey, "/app/"));
if (first) connect(first.href, false).then(() => {
  if (directFile) openDirectNotice(directFile, first.pathname);
  else if (launchParams.get("workspace") === "1") showTab("party-workspace");
}).catch(error => {
  if (!target) note(fileStatus, navigator.onLine ? error.message : "The share is offline. Open Generate QR to send a file by camera.", true);
});
