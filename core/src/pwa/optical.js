import { activity, amount, byId, makeSink, note, received, safeName, token } from "./transfers.js";

const scanner = byId("scanner"), camera = byId("camera"), canvas = byId("scan-canvas");
const pixels = canvas.getContext("2d", { willReadFrequently: true });
let scanId = 0, stream, handler, onStop, scanning = false;

export function drawCode(surface, content) {
  const qr = window.qrcode(0, "M");
  qr.addData(content, "Byte");
  qr.make();
  const quiet = 4, size = qr.getModuleCount(), cell = 6;
  surface.width = surface.height = (size + quiet * 2) * cell;
  const ctx = surface.getContext("2d");
  ctx.fillStyle = "#fff";
  ctx.fillRect(0, 0, surface.width, surface.height);
  ctx.fillStyle = "#000";
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    if (qr.isDark(y, x)) ctx.fillRect((x + quiet) * cell, (y + quiet) * cell, cell, cell);
  }
}

function decode(source, width, height) {
  const scale = Math.min(1, 960 / Math.max(width, height));
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  pixels.drawImage(source, 0, 0, canvas.width, canvas.height);
  const image = pixels.getImageData(0, 0, canvas.width, canvas.height);
  return window.jsQR(image.data, image.width, image.height, { inversionAttempts: "dontInvert" })?.data;
}
async function deliver(text) {
  if (!text || scanning || !handler) return;
  const id = scanId;
  scanning = true;
  try {
    if (await handler(text) && id === scanId && scanner.open) scanner.close();
  } catch (error) {
    if (id === scanId) note(byId("scan-status"), error.message, true);
  } finally { scanning = false; }
}
export async function scanQr(title, accept, cancel, still = true) {
  if (scanner.open) return;
  const id = ++scanId;
  handler = accept;
  onStop = cancel;
  camera.hidden = true;
  byId("scan-still").hidden = !still;
  byId("scan-title").textContent = title;
  scanner.showModal();
  if (!navigator.mediaDevices?.getUserMedia) {
    note(byId("scan-status"), still ? "Choose a photo of the QR, or scan with the phone’s Camera app."
      : "Open the saved app from a trusted HTTPS address to scan a QR video.", !still);
    return;
  }
  note(byId("scan-status"), "Point the camera at the QR code.");
  try {
    const opened = await navigator.mediaDevices.getUserMedia({ audio: false, video: { facingMode: { ideal: "environment" }, width: { ideal: 1280 } } });
    if (scanId !== id || !scanner.open) {
      opened.getTracks().forEach(track => track.stop());
      return;
    }
    stream = opened;
    camera.srcObject = stream;
    camera.hidden = false;
    await camera.play();
    let previous = 0;
    const tick = now => {
      if (id !== scanId || !scanner.open) return;
      if (!scanning && camera.videoWidth && now - previous >= 30 && camera.readyState >= 2) {
        previous = now;
        deliver(decode(camera, camera.videoWidth, camera.videoHeight));
      }
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  } catch {
    if (id === scanId) note(byId("scan-status"), "Camera access is unavailable. Check Safari’s camera permission.", true);
  }
}
scanner.addEventListener("close", () => {
  scanId++;
  handler = null;
  const cancel = onStop;
  onStop = null;
  stream?.getTracks().forEach(track => track.stop());
  stream = camera.srcObject = null;
  cancel?.();
});
byId("scan-close").onclick = () => scanner.close();
byId("scan-image").onchange = async event => {
  const file = event.target.files[0];
  event.target.value = "";
  if (!file) return;
  const url = URL.createObjectURL(file), image = new Image();
  try {
    image.src = url;
    await image.decode();
    const text = decode(image, image.naturalWidth, image.naturalHeight);
    if (!text) throw new Error("No QR code found in that photo.");
    await deliver(text);
  } catch (error) { note(byId("scan-status"), error.message, true); }
  finally { URL.revokeObjectURL(url); }
};

async function digest(blob) {
  const hash = window.sha256.create();
  const stream = blob.stream().getReader();
  for (;;) {
    const { done, value } = await stream.read();
    if (done) return hash.hex();
    hash.update(value);
  }
}
function base64(bytes) {
  return btoa(String.fromCharCode(...bytes));
}
function ownManifest(file, hash, chunkBytes) {
  const encoded = new TextEncoder();
  let name = safeName(file.name);
  while (encoded.encode(name).length > 255) name = Array.from(name).slice(0, -1).join("");
  return { id: token(), name, bytes: file.size, sha256: hash, repair: null, host: "Molo Share web", chunk_bytes: chunkBytes };
}
function manifestFrom(frame) {
  const frames = frame.chunk_bytes ?? 240;
  if (![240, 480, 600].includes(frames) || !/^[\da-f-]{32,36}$/i.test(frame.id) ||
      typeof frame.name !== "string" || !frame.name || /[\/\\:\u0000-\u001f\u007f]/.test(frame.name) ||
      frame.name === "." || frame.name === ".." ||
      new TextEncoder().encode(frame.name).length > 255 ||
      !Number.isSafeInteger(frame.bytes) || frame.bytes < 0 || !/^[a-f\d]{64}$/i.test(frame.sha256)) {
    throw new Error("This QR transfer has invalid file information.");
  }
  return { ...frame, chunk_bytes: frames };
}
const chunks = manifest => Math.ceil(manifest.bytes / manifest.chunk_bytes);
const fps = () => Math.min(60, Math.max(1, Math.round(Number(byId("fps").value) || 12)));
const loopLength = manifest => chunks(manifest) + Math.max(1, Math.ceil(chunks(manifest) / 8));

class ChunkMap {
  #pages = new Map();
  has(index) {
    const page = this.#pages.get(Math.floor(index / 32768));
    return Boolean(page?.[Math.floor(index / 8) % 4096] & (1 << (index % 8)));
  }
  set(index, marked) {
    const pageIndex = Math.floor(index / 32768);
    let page = this.#pages.get(pageIndex);
    if (!page) {
      page = new Uint8Array(4096);
      this.#pages.set(pageIndex, page);
    }
    const slot = Math.floor(index / 8) % 4096, mask = 1 << (index % 8);
    if (marked) page[slot] |= mask;
    else page[slot] &= ~mask;
  }
}

export function setupOptical(resolveRepair, openSaved) {
  let send, generation = 0, playing = false, receive, run, nextRepair = 0;
  const play = byId("qr-play"), rate = byId("qr-rate");
  const report = () => {
    const capacity = send ? send.manifest.bytes / loopLength(send.manifest) : Number(byId("chunk-size").value) * 8 / 9;
    rate.textContent = amount(capacity * fps()) + "/s estimated payload";
  };
  byId("fps").oninput = byId("chunk-size").onchange = report;
  report();
  byId("qr-file").onchange = async event => {
    const file = event.target.files[0];
    event.target.value = "";
    if (!file) return;
    const id = ++generation;
    playing = false;
    send = null;
    byId("qr-out").hidden = true;
    byId("qr-out-status").hidden = false;
    note(byId("qr-out-status"), "Preparing " + file.name + "…");
    try {
      const manifest = ownManifest(file, await digest(file), Number(byId("chunk-size").value));
      if (id !== generation) return;
      send = { file, manifest, cursor: 0 };
      drawCode(byId("qr-code"), "MOLOSTART:" + JSON.stringify(manifest));
      byId("qr-out").hidden = false;
      play.textContent = "Start playback";
      note(byId("qr-out-status"), "Let the receiving device scan this code, then start playback.");
      report();
    } catch (error) { if (id === generation) note(byId("qr-out-status"), error.message, true); }
  };
  play.onclick = () => {
    if (!send) return;
    playing = !playing;
    const id = ++generation;
    play.textContent = playing ? "Pause playback" : "Resume playback";
    if (!playing) return;
    note(byId("qr-out-status"), send.manifest.name + " · Looping QR frames");
    const step = async () => {
      if (!playing || generation !== id) return;
      const begin = performance.now(), { file, manifest, cursor } = send;
      try {
        let frame;
        if (cursor % 9 === 0) frame = { t: "m", ...manifest };
        else {
          const index = cursor - Math.floor(cursor / 9) - 1;
          const start = index * manifest.chunk_bytes;
          const data = new Uint8Array(await file.slice(start, start + manifest.chunk_bytes).arrayBuffer());
          frame = { t: "c", id: manifest.id, index, data: base64(data) };
        }
        if (!playing || generation !== id) return;
        drawCode(byId("qr-code"), "MOLO1:" + JSON.stringify(frame));
        send.cursor = (cursor + 1) % loopLength(manifest);
        setTimeout(step, Math.max(0, 1000 / fps() - (performance.now() - begin)));
      } catch (error) {
        playing = false;
        play.textContent = "Resume playback";
        note(byId("qr-out-status"), error.message, true);
      }
    };
    step();
  };

  const repairButton = byId("qr-repair");
  const opticalStatus = byId("qr-in-status");
  async function stopScanning() {
    clearInterval(run);
    run = null;
    repairButton.hidden = true;
    if (receive && !receive.finished) {
      const interrupted = receive;
      receive = null;
      await interrupted.sink.discard();
      interrupted.row.finish("Scan canceled");
    }
  }
  async function acceptChunk(frame, current) {
    if (receive !== current || current.finished || frame.t !== "c" || frame.id !== current.manifest.id ||
        !Number.isSafeInteger(frame.index) || frame.index < 0 || frame.index >= chunks(current.manifest) ||
        current.seen.has(frame.index)) return;
    if (typeof frame.data !== "string" || frame.data.length > 800) throw new Error("Invalid QR chunk.");
    const offset = frame.index * current.manifest.chunk_bytes;
    const bytes = Uint8Array.from(atob(frame.data), c => c.charCodeAt(0));
    if (bytes.length !== Math.min(current.manifest.chunk_bytes, current.manifest.bytes - offset)) throw new Error("Invalid QR chunk length.");
    current.seen.set(frame.index, true);
    try { await current.sink.writeAt(offset, bytes); }
    catch (error) { current.seen.set(frame.index, false); throw error; }
    current.bytes += bytes.length;
    current.row.update(current.bytes, current.manifest.bytes);
    const now = performance.now();
    if (now - current.lastRead >= 250 || current.bytes === current.manifest.bytes) {
      current.lastRead = now;
      note(byId("scan-status"), amount(current.bytes) + " of " + amount(current.manifest.bytes));
    }
  }
  async function verify(current) {
    if (receive !== current || current.finished || current.bytes !== current.manifest.bytes) return false;
    current.finished = true;
    note(byId("scan-status"), "Verifying file…");
    try {
      const record = await current.sink.complete(current.manifest.name);
      if (await digest(await current.sink.file()) !== current.manifest.sha256.toLowerCase()) {
        throw new Error("File verification failed. Restart the scan.");
      }
      received(record, current.row, openSaved);
      note(opticalStatus, record.name + " is ready in Activity.");
    } catch (error) {
      await current.sink.discard();
      current.row.finish(error.message, true);
      note(opticalStatus, error.message, true);
    }
    return true;
  }
  async function repair() {
    const current = receive;
    if (!current?.repair || current.finished || current.repairing || current.writing) return;
    const missing = [];
    for (let at = current.firstMissing; at < chunks(current.manifest) && missing.length < 512; at++) {
      if (!current.seen.has(at)) missing.push(at);
    }
    if (!missing.length) return;
    current.firstMissing = missing[0];
    current.repairing = true;
    try {
      const response = await fetch(new URL("repair", current.repair), {
        method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(missing),
        signal: AbortSignal.timeout(6000),
      });
      if (!response.ok) return;
      for (const frame of await response.json()) await acceptChunk(frame, current);
      if (!current.writing && await verify(current) && scanner.open) scanner.close();
    } catch { /* The QR stream can fill the same missing chunks. */ }
    finally { current.repairing = false; }
  }
  repairButton.onclick = repair;
  byId("qr-receive").onclick = () => scanQr("Scan transfer QR", async text => {
    const setup = text.startsWith("MOLOSTART:");
    if (text.length > 2400 || !(setup || text.startsWith("MOLO1:"))) return false;
    const frame = JSON.parse(text.slice(setup ? 10 : 6));
    if (!receive && (setup || frame.t === "m")) {
      const manifest = manifestFrom(frame);
      const sink = await makeSink();
      if (!scanner.open) { await sink.discard(); return false; }
      const repairAddress = manifest.repair && resolveRepair(manifest.repair);
      const row = activity(manifest.name);
      receive = { manifest, sink, row, repair: repairAddress, bytes: 0, seen: new ChunkMap(), firstMissing: 0, lastRead: 0 };
      row.update(0, manifest.bytes, true);
      row.actions.append(Object.assign(document.createElement("button"), { type: "button", textContent: "Cancel", onclick: () => scanner.close() }));
      if (repairAddress) {
        repairButton.hidden = false;
        nextRepair = performance.now() + 3800;
        if (setup) fetch(new URL("start", repairAddress), { method: "POST" }).catch(() => {});
        run = setInterval(() => { if (performance.now() >= nextRepair) repair(); }, 1800);
      }
      note(byId("scan-status"), repairAddress ? "Waiting for data frames…" : "Ask the sender to start playback.");
    }
    const current = receive;
    if (!current) return false;
    current.writing = true;
    try { if (!setup) await acceptChunk(frame, current); }
    finally { current.writing = false; }
    return !current.repairing && await verify(current);
  }, () => {
    stopScanning();
    receive = null;
  }, false);
}
