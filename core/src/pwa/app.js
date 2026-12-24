import { amount, byId, button, download, note, previewSaved, readSetting, restoreSaved, saveSetting, setRegistration, upload } from "./transfers.js";
import { openViewer, videoThumbnail } from "./media.js";
import { drawCode, scanQr, setupOptical } from "./optical.js";
import { setupNearby } from "./nearby.js";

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
const workspace = byId("workspace"), alphabet = byId("alphabet"), selectedLetter = byId("letter");
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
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
let target, folder = "", rootName = "Shared files", revision, folderStamp, entries = [], requestId = 0;
let watchRunning = false, loading = false;
let viewObserver, coverGeneration = 0, letterTimer;

function showTab(tab) {
  for (const section of document.querySelectorAll("main > .page")) section.hidden = section.id !== tab;
  for (const button of document.querySelectorAll("[data-tab]")) {
    if (button.dataset.tab === tab) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  workspace.scrollTop = 0;
  selectedLetter.hidden = true;
}
for (const tab of document.querySelectorAll("[data-tab]")) tab.onclick = () => showTab(tab.dataset.tab);
byId("pair").onclick = () => showTab("nearby");

function isPrivate(host) {
  const octets = host.split(".");
  if (octets.length !== 4 || octets.some(value => !/^\d{1,3}$/.test(value) || Number(value) > 255)) return false;
  const [a, b] = octets.map(Number);
  return a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 169 && b === 254);
}
function parseLink(value) {
  try {
    const url = new URL(value.trim(), location.origin);
    if (!/^\/[sr]\/(?:[a-f\d]{32}|[a-f\d]{8}(?:-[a-f\d]{4}){3}-[a-f\d]{12})\/?$/i.test(url.pathname)
        || !["http:", "https:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) return null;
    if (url.origin !== location.origin && !isPrivate(url.hostname)) return null;
    url.pathname = url.pathname.replace(/\/?$/, "/");
    return url;
  } catch { return null; }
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
  indicator.textContent = message;
  indicator.dataset.connected = String(connected);
  byId("send").hidden = !connected;
  byId("refresh").hidden = !connected || target.pathname.startsWith("/r/");
}
async function connect(value, navigate = true) {
  let link = parseLink(value);
  if (!link) throw new Error("Use a pairing or inbox link from a Molo Share device on your network.");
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
    target = link;
    clearGallery();
    byId("folder").textContent = "Send to inbox";
    note(fileStatus, "Choose files to send to the connected device.");
  } else {
    const info = await library(link);
    target = link;
    rootName = info.name;
    revision = info.revision;
    await load("");
  }
  saveSetting(pairKey, link.pathname);
  history.replaceState(null, "", "/app/");
  byId("pair-link").value = link.href;
  byId("disconnect").hidden = byId("share-link").hidden = byId("pair-code").hidden = false;
  drawCode(byId("pair-code"), link.href);
  connection(true, "Device connected");
  note(pairStatus, "Device connected.");
  showTab("files");
}
async function library(base, path) {
  const url = endpoint("library", path === undefined ? {} : { path }, base);
  const response = await fetch(url, { cache: "no-store", headers: presenceHeaders });
  if (response.status === 404) throw new Error("This pairing link has expired. Scan the current code on the sharing device.");
  if (!response.ok) throw new Error("The shared folder is unavailable.");
  return response.json();
}
byId("pair-form").onsubmit = async event => {
  event.preventDefault();
  try { await connect(byId("pair-link").value); } catch (error) { note(pairStatus, error.message, true); }
};
byId("pair-scan").onclick = () => scanQr("Pair a device", async value => {
  if (!parseLink(value)) return false;
  await connect(value);
  return true;
});
byId("share-link").onclick = async () => {
  try {
    if (navigator.share) await navigator.share({ title: "Molo Share", url: target.href });
    else if (navigator.clipboard) { await navigator.clipboard.writeText(target.href); note(pairStatus, "Pairing link copied."); }
    else {
      byId("pair-link").focus();
      byId("pair-link").select();
      note(pairStatus, "Copy the selected link.");
    }
  } catch (error) { if (error.name !== "AbortError") note(pairStatus, error.message, true); }
};
byId("disconnect").onclick = () => {
  requestId++;
  saveSetting(pairKey, "");
  target = revision = folderStamp = undefined;
  loading = false;
  clearGallery();
  connection(false, "Disconnected");
  byId("disconnect").hidden = byId("share-link").hidden = byId("pair-code").hidden = true;
  byId("pair-link").value = "";
  byId("folder").textContent = "Shared files";
  note(pairStatus, "Disconnected.");
  note(fileStatus, "Open a Molo Share pairing link or connect a device.");
};
byId("upload").onchange = event => {
  if (target) for (const file of event.target.files) upload(file, target);
  event.target.value = "";
};
function clearGallery() {
  coverGeneration++;
  viewObserver?.disconnect();
  items.replaceChildren();
  entries = [];
  alphabet.hidden = true;
  byId("up").hidden = true;
  byId("file-count").textContent = "";
}
async function load(path, quiet = false) {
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
    renderGrid(base, revision);
    byId("file-count").textContent = data.length + (data.length === 1 ? " item" : " items");
    note(fileStatus, data.length ? "" : "This folder is empty.");
    if (!quiet) workspace.scrollTop = 0;
    connection(true, "Device connected");
  } catch (error) {
    if (id === requestId && !quiet) note(fileStatus, error.message.startsWith("This ") ? error.message : "Could not load this folder. Check Wi‑Fi and refresh.", true);
  } finally {
    if (id === requestId) loading = false;
  }
}
byId("up").onclick = () => load(folder.split("/").slice(0, -1).join("/"));
byId("refresh").onclick = () => load(folder);
async function watch() {
  if (!target || target.pathname.startsWith("/r/") || document.hidden || watchRunning) return;
  const base = target, path = folder, id = requestId;
  watchRunning = true;
  try {
    const info = await library(base, !loading && !byId("files").hidden ? path : undefined);
    if (base !== target) return;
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
        if (typeof info.directory.stamp === "string" && info.directory.stamp !== folderStamp) await load(path, true);
        else if (info.directory.stamp === null && path) await load("");
      }
    }
  } catch {
    if (base === target) {
      byId("connection").textContent = "Share unavailable";
      byId("connection").dataset.connected = "false";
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
  if (entry.directory) return load(entry.path);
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
function renderGrid(base, rev) {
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
    if (!entry.directory) {
      const save = button("", () => download(entry, fileURL(entry.path, true, base, rev), openSaved));
      save.className = "icon";
      save.setAttribute("aria-label", "Download " + entry.name);
      save.append(glyph("download"));
      caption.append(save);
    }
    const letter = initial(entry.name);
    if (!targets.has(letter)) targets.set(letter, row);
    pending.set(tile, entry);
    grid.append(row);
  }
  items.replaceChildren(grid);
  for (const tile of pending.keys()) if (tile.dataset.kind !== "file") viewObserver.observe(tile);
  renderAlphabet(targets);
}
function renderAlphabet(targets) {
  alphabet.replaceChildren();
  alphabet.hidden = !targets.size;
  let active;
  function jump(letter, target) {
    if (letter === active) return;
    active = letter;
    for (const key of alphabet.children) key.toggleAttribute("data-selected", key.textContent === letter);
    const bounds = alphabet.getBoundingClientRect();
    selectedLetter.textContent = letter;
    selectedLetter.hidden = false;
    selectedLetter.style.left = Math.max(8, bounds.left - 67) + "px";
    selectedLetter.style.top = bounds.top + "px";
    clearTimeout(letterTimer);
    letterTimer = setTimeout(() => {
      active = null;
      selectedLetter.hidden = true;
      for (const key of alphabet.children) key.removeAttribute("data-selected");
    }, 750);
    navigator.vibrate?.(9);
    workspace.scrollTo({ top: workspace.scrollTop + target.getBoundingClientRect().top - workspace.getBoundingClientRect().top - 8,
      behavior: reducedMotion.matches ? "auto" : "smooth" });
  }
  for (const [letter, target] of targets) {
    const key = button(letter, () => jump(letter, target));
    key.setAttribute("aria-label", "Jump to " + letter);
    alphabet.append(key);
  }
  const track = event => {
    const key = document.elementFromPoint(event.clientX, event.clientY)?.closest("button");
    if (key?.parentElement === alphabet) jump(key.textContent, targets.get(key.textContent));
  };
  alphabet.onpointerdown = event => {
    alphabet.setPointerCapture(event.pointerId);
    track(event);
  };
  alphabet.onpointermove = event => { if (alphabet.hasPointerCapture(event.pointerId)) track(event); };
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
setupOptical(resolveRepair, openSaved);
setupNearby(openSaved);
restoreSaved(openSaved);

const theme = byId("theme");
function applyTheme(value) {
  if (value === "system") document.documentElement.removeAttribute("data-theme");
  else document.documentElement.dataset.theme = value;
  const dark = value === "dark" || (value === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  document.querySelector('meta[name="theme-color"]').content = dark ? "#17141e" : "#eeedf8";
}
theme.value = readSetting("molo-theme", "system");
applyTheme(theme.value || "system");
theme.onchange = () => { saveSetting("molo-theme", theme.value); applyTheme(theme.value); };
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => applyTheme(theme.value));
byId("secure-note").hidden = window.isSecureContext;
if (matchMedia("(display-mode: standalone)").matches || navigator.standalone) byId("install").hidden = true;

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
  });
}
const first = parseLink(location.href) ?? parseLink(readSetting(pairKey, "/app/"));
if (first) connect(first.href, false).catch(error => {
  if (!target) note(fileStatus, navigator.onLine ? error.message : "The share is offline. Nearby and Offline QR are still available.", true);
});
