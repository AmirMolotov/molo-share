export const byId = id => document.getElementById(id);
export const amount = value => new Intl.NumberFormat().format(Math.max(0, Math.round(value))) + " B";
const records = new Map();
const historyKey = "molo-saved-files";
let registration;
let storageMode;
let database;

export function readSetting(key, fallback = "") {
  try { return localStorage.getItem(key) ?? fallback; } catch { return fallback; }
}
export function saveSetting(key, value) {
  try { localStorage.setItem(key, value); } catch { /* Storage can be disabled. */ }
}
export function note(element, message = "", error = false) {
  element.textContent = message;
  element.dataset.error = String(error);
}
export function button(text, action) {
  const node = document.createElement("button");
  node.type = "button";
  node.textContent = text;
  node.addEventListener("click", action);
  return node;
}
export function setRegistration(value) { registration = value; }
export function token() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
}
export function safeName(input) {
  const name = input.replace(/[<>:"/\\|?*\u0000-\u001f\u007f]/g, "_").trim().replace(/[. ]+$/, "");
  const stem = name.split(".")[0].trim();
  return /^(con|nul|aux|prn|com[0-9¹²³]|lpt[0-9¹²³])$/i.test(stem) ? "_" + name : name || "Received file";
}

export function activity(name) {
  byId("empty-activity").hidden = true;
  const item = document.createElement("li"), title = document.createElement("strong");
  const detail = document.createElement("span"), progress = document.createElement("progress");
  const actions = document.createElement("div");
  title.textContent = name;
  title.title = name;
  detail.className = "detail";
  progress.hidden = true;
  progress.setAttribute("aria-label", "Transfer progress for " + name);
  actions.className = "actions";
  item.append(title, progress, detail, actions);
  byId("activity").prepend(item);
  const started = performance.now();
  let painted = 0;
  return {
    actions,
    update(received, total, force = false) {
      const now = performance.now();
      if (!force && now - painted < 150 && received !== total) return;
      painted = now;
      progress.hidden = false;
      if (total > 0) {
        progress.max = total;
        progress.value = received;
      } else {
        progress.removeAttribute("value");
      }
      const rate = (received * 1000) / Math.max(100, now - started);
      const remaining = total >= 0 ? " · " + amount(total - received) + " left" : "";
      detail.textContent = amount(received) + remaining + " · " + amount(rate) + "/s";
    },
    finish(message, error = false) {
      progress.hidden = true;
      actions.replaceChildren();
      note(detail, message, error);
    },
  };
}

async function workerWriter(name) {
  const worker = new Worker("/app/storage-worker.js");
  const pending = new Map();
  let serial = 0;
  let failure;
  worker.onmessage = ({ data }) => {
    const task = pending.get(data.id);
    pending.delete(data.id);
    if (data.error) task?.reject(new Error(data.error));
    else task?.resolve();
  };
  worker.onerror = event => {
    failure = new Error(event.message || "Browser storage is unavailable.");
    for (const task of pending.values()) task.reject(failure);
    pending.clear();
  };
  const call = (action, data = {}) => new Promise((resolve, reject) => {
    if (failure) return reject(failure);
    const id = ++serial;
    pending.set(id, { resolve, reject });
    try { worker.postMessage({ id, action, ...data }); }
    catch (error) { pending.delete(id); reject(error); }
  });
  try { await call("open", { name }); }
  catch (error) { worker.terminate(); throw error; }
  const stop = async action => {
    try { await call(action); } finally { worker.terminate(); }
  };
  return {
    write: bytes => call("write", bytes.type === "write" ? { offset: bytes.position, bytes: bytes.data } : { bytes }),
    close: () => stop("close"),
    abort: () => stop("abort"),
  };
}
async function fileSink(mode) {
  const root = await navigator.storage.getDirectory();
  const id = "molo-" + token();
  const handle = await root.getFileHandle(id, { create: true });
  let writer;
  try {
    writer = mode === "file" ? await handle.createWritable() : await workerWriter(id);
  } catch (error) {
    await root.removeEntry(id).catch(() => {});
    throw error;
  }
  let closed = false;
  return {
    id,
    write: data => writer.write(data),
    writeAt: (offset, data) => writer.write({ type: "write", position: offset, data }),
    async complete(name) {
      await writer.close();
      closed = true;
      return { id, name, size: (await handle.getFile()).size };
    },
    file: () => handle.getFile(),
    async discard() {
      if (!closed) await writer.abort().catch(() => {});
      await root.removeEntry(id).catch(() => {});
    },
  };
}
function chunksDatabase() {
  database ??= new Promise((resolve, reject) => {
    const request = indexedDB.open("Molo Share files", 1);
    request.onupgradeneeded = () => request.result.createObjectStore("chunks");
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  return database;
}
async function transaction(mode, action) {
  const db = await chunksDatabase();
  return new Promise((resolve, reject) => {
    const tx = db.transaction("chunks", mode);
    const request = action(tx.objectStore("chunks"));
    tx.oncomplete = () => resolve(request.result);
    tx.onabort = tx.onerror = () => reject(tx.error || request.error);
  });
}
const fileRange = id => IDBKeyRange.bound([id, 0], [id, Number.MAX_SAFE_INTEGER]);
async function indexedFile(id) {
  return new Blob(await transaction("readonly", store => store.getAll(fileRange(id))));
}
function databaseSink() {
  const id = "molo-" + token();
  let length = 0;
  const writeAt = (offset, bytes) => {
    length = Math.max(length, offset + bytes.byteLength);
    return transaction("readwrite", store => store.put(new Blob([bytes]), [id, offset]));
  };
  return {
    write: bytes => writeAt(length, bytes),
    writeAt,
    complete: async name => ({ id, name, size: length, storage: "indexeddb" }),
    file: () => indexedFile(id),
    discard: () => transaction("readwrite", store => store.delete(fileRange(id))),
  };
}
async function pickStorage() {
  if (navigator.storage?.getDirectory) {
    for (const mode of ["file", "worker"]) {
      let probe;
      try {
        probe = await fileSink(mode);
        await probe.write(Uint8Array.of(1));
        if ((await probe.complete("probe")).size === 1) return mode;
      } catch { /* Some engines implement the API without a usable backing store. */ }
      finally { await probe?.discard().catch(() => {}); }
    }
  }
  await chunksDatabase();
  return "indexeddb";
}
export async function makeSink() {
  if (!window.isSecureContext) throw new Error("Open Molo Share over trusted HTTPS to save files inside the app.");
  storageMode ??= pickStorage();
  const mode = await storageMode;
  return mode === "indexeddb" ? databaseSink() : fileSink(mode);
}
async function storedFile(record) {
  if (!/^molo-[\da-f]{32}$/.test(record.id)) throw new Error("Unknown saved file");
  if (record.storage === "indexeddb") return indexedFile(record.id);
  const root = await navigator.storage.getDirectory();
  return (await root.getFileHandle(record.id)).getFile();
}
function persist() {
  saveSetting(historyKey, JSON.stringify([...records.values()]));
}
function presentFile(record, row, openSaved) {
  row.finish(amount(record.size) + " · Ready to save");
  const failure = () => row.finish("This saved copy is unavailable.", true);
  row.actions.append(button("Save", async () => {
    try {
      const file = await storedFile(record);
      const url = URL.createObjectURL(file);
      const link = document.createElement("a");
      link.href = url;
      link.download = record.name;
      document.body.append(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
    } catch { failure(); }
  }), button("Open", () => previewSaved(record.id, openSaved).catch(failure)));
}
export async function previewSaved(id, openSaved) {
  const record = records.get(id);
  if (!record) return;
  await openSaved(record, await storedFile(record));
}
export function restoreSaved(openSaved) {
  let saved;
  try { saved = JSON.parse(readSetting(historyKey, "[]")); } catch { return; }
  if (!Array.isArray(saved)) return;
  for (const item of saved) {
    if (!item || !/^molo-[\da-f]{32}$/.test(item.id) || typeof item.name !== "string") continue;
    records.set(item.id, item);
    presentFile(item, activity(item.name), openSaved);
  }
}
export function received(record, row, openSaved) {
  records.set(record.id, record);
  persist();
  presentFile(record, row, openSaved);
  if (registration && window.Notification?.permission === "granted") {
    registration.showNotification("File ready", {
      body: record.name, icon: "/app/icon-192.png", data: { id: record.id },
    }).catch(() => {});
  }
}
export async function download(entry, url, openSaved) {
  const row = activity(entry.name);
  const browserDownload = start => {
    row.finish("Save the file with your browser.");
    const link = document.createElement("a");
    link.className = "button";
    link.href = url;
    link.download = entry.name;
    link.textContent = "Download";
    row.actions.append(link);
    if (start) link.click();
  };
  if (!window.isSecureContext) {
    browserDownload(true);
    return;
  }
  let sink;
  try { sink = await makeSink(); } catch {
    browserDownload(false);
    return;
  }
  const controller = new AbortController();
  row.actions.append(button("Cancel", () => controller.abort()));
  try {
    const response = await fetch(url, { signal: controller.signal, cache: "no-store" });
    if (!response.ok || !response.body) throw new Error("The shared file is unavailable.");
    const reader = response.body.getReader();
    const length = response.headers.get("content-length");
    const total = length === null ? (entry.bytes ?? -1) : Number(length);
    let bytes = 0;
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      await sink.write(value);
      bytes += value.byteLength;
      row.update(bytes, total);
    }
    if (total >= 0 && bytes !== total) throw new Error("The download ended early. Try again.");
    received(await sink.complete(entry.name), row, openSaved);
  } catch (error) {
    controller.abort();
    await sink.discard();
    row.finish(error.name === "AbortError" ? "Canceled" : error.message, error.name !== "AbortError");
  }
}
export function upload(file, target) {
  const row = activity(file.name);
  const request = new XMLHttpRequest();
  const url = new URL("upload", target);
  url.searchParams.set("name", safeName(file.name));
  url.searchParams.set("bytes", String(file.size));
  request.open("POST", url);
  request.setRequestHeader("Content-Type", "application/octet-stream");
  row.actions.append(button("Cancel", () => request.abort()));
  request.upload.onprogress = event => row.update(event.loaded, file.size);
  request.onload = () => {
    if (request.status === 201) row.finish(amount(file.size) + " · Sent to inbox");
    else if (request.status === 404) row.finish("This inbox link expired. Scan the current pairing QR.", true);
    else row.finish("The receiving device could not save this file (HTTP " + request.status + ").", true);
  };
  request.onerror = () => row.finish("Could not reach the receiving device. Check the local network.", true);
  request.onabort = () => row.finish("Canceled");
  row.update(0, file.size, true);
  try { request.send(file); } catch { row.finish("The browser could not send this file.", true); }
}
