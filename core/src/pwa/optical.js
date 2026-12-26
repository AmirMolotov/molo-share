import { activity, amount, byId, makeSink, note, received, safeName, token } from "./transfers.js";

const scanner = byId("scanner"), camera = byId("camera"), canvas = byId("scan-canvas");
const preview = byId("scan-preview"), guides = byId("scan-guides");
const scanAction = byId("scan-action");
const scanAgain = byId("scan-again");
const still = byId("scan-still");
const scanImage = byId("scan-image");
const webcamControls = byId("webcam-controls"), webcam = byId("scan-camera");
const startWebcam = byId("scan-camera-start"), findWebcams = byId("scan-camera-find");
const pixels = canvas.getContext("2d", { willReadFrequently: true });
let scanId = 0, stream, handler, onStop, scanning = false;
let awaitingChoice = false;
let startingCamera = false;
const scanPrompt = () => navigator.mediaDevices?.getUserMedia
  ? "Point the camera at a party invite, Remote Control code, or offline transfer."
  : "Choose a photo of a Molo Share QR.";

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
  const scale = Math.min(1, 1280 / Math.max(width, height));
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  pixels.drawImage(source, 0, 0, canvas.width, canvas.height);
  const image = pixels.getImageData(0, 0, canvas.width, canvas.height);
  return window.jsQR(image.data, image.width, image.height, { inversionAttempts: "dontInvert" })?.data;
}
async function performScan(work) {
  if (scanning || !scanner.open) return;
  const id = scanId;
  scanning = true;
  try {
    if (await work() && id === scanId && scanner.open) scanner.close();
  } catch (error) {
    if (id === scanId && scanner.open) note(byId("scan-status"), error.message, true);
  } finally { scanning = false; }
}

function clearScanAction() {
  awaitingChoice = false;
  guides.hidden = camera.hidden;
  scanAction.hidden = true;
  scanAction.onclick = null;
  scanAgain.hidden = true;
  scanImage.disabled = false;
}

export function offerScanAction(message, label, action) {
  awaitingChoice = true;
  guides.hidden = true;
  note(byId("scan-status"), message);
  scanAction.textContent = label;
  scanAction.hidden = false;
  scanAgain.hidden = false;
  scanImage.disabled = true;
  scanAction.onclick = () => performScan(async () => {
    const id = scanId;
    scanAction.disabled = true;
    scanAgain.disabled = true;
    try {
      const done = await action();
      if (id === scanId) clearScanAction();
      return done;
    } finally {
      scanAction.disabled = false;
      scanAgain.disabled = false;
    }
  });
}

scanAgain.onclick = () => {
  clearScanAction();
  note(byId("scan-status"), scanPrompt());
};

function deliver(text) {
  if (text && handler && !awaitingChoice) return performScan(() => handler(text));
}

export async function scanQr(accept, cancel, options = {}) {
  if (scanner.open || handler) return;
  const id = ++scanId;
  handler = accept;
  onStop = cancel;
  camera.hidden = true;
  preview.hidden = true;
  webcamControls.hidden = true;
  still.hidden = false;
  clearScanAction();
  scanner.showModal();
  if (options.photo || !navigator.mediaDevices?.getUserMedia) {
    note(byId("scan-status"), options.photo ? "Choose a photo containing a Molo Share QR."
      : "Choose a photo of a QR. Live scanning requires HTTPS or localhost.");
    return;
  }
  if (options.camera) {
    note(byId("scan-status"), "Opening " + options.camera + "…");
    // The Windows host initially loads this document in a hidden WebView.
    await new Promise(resolve => requestAnimationFrame(resolve));
    if (id !== scanId || !scanner.open) return;
    await openChosenWebcam(id, options.camera);
  } else {
    webcamControls.hidden = false;
    await listWebcams(id).catch(() => {});
    if (id === scanId && scanner.open) note(byId("scan-status"), "Choose a webcam to start scanning.");
  }
}

function sameWebcam(label, name) {
  const normalize = value => value.toLowerCase().replace(/[^a-z0-9]/g, "");
  const wanted = normalize(name);
  return wanted.length > 0 && normalize(label).includes(wanted);
}

function matchingCamera(name) {
  return Array.from(webcam.options).find(option =>
    option.dataset.named && option.value && sameWebcam(option.textContent, name));
}

async function openChosenWebcam(id, name) {
  let probe;
  try {
    await listWebcams(id).catch(() => {});
    if (id !== scanId || !scanner.open) return;
    let match = matchingCamera(name);
    if (!match) {
      // Labels are withheld until the origin has camera permission.
      probe = await navigator.mediaDevices.getUserMedia({ audio: false, video: { width: { ideal: 1280 } } });
      if (id !== scanId || !scanner.open) return;
      if (sameWebcam(probe.getVideoTracks()[0]?.label || "", name)) {
        const selected = probe;
        probe = null;
        await showWebcam(id, "", selected, name);
        return;
      }
      await listWebcams(id);
      match = matchingCamera(name);
    }
    if (id !== scanId || !scanner.open) return;
    if (!match) throw new Error("Webcam name unavailable");
    probe?.getTracks().forEach(track => track.stop());
    probe = null;
    await showWebcam(id, match.value, null, name);
  } catch {
    if (id === scanId && scanner.open) cameraError(name);
  } finally {
    probe?.getTracks().forEach(track => track.stop());
  }
}

async function listWebcams(id) {
  const entries = await navigator.mediaDevices.enumerateDevices?.() || [];
  if (id !== scanId || !scanner.open) return;
  const devices = entries.filter(device => device.kind === "videoinput");
  webcam.replaceChildren(new Option("System default", ""), ...devices.filter(device => device.deviceId).map((device, index) => {
    const option = new Option(device.label || "Webcam " + (index + 1), device.deviceId);
    if (device.label) option.dataset.named = "true";
    return option;
  }));
}

function cameraBusy(value) {
  startingCamera = value;
  webcam.disabled = startWebcam.disabled = findWebcams.disabled = value;
}

async function findCameraLabels(id) {
  if (startingCamera || !scanner.open) return;
  cameraBusy(true);
  try {
    const probe = await navigator.mediaDevices.getUserMedia({ audio: false, video: true });
    try { await listWebcams(id); }
    finally { probe.getTracks().forEach(track => track.stop()); }
  } catch {
    if (id === scanId && scanner.open) note(byId("scan-status"), "Could not list webcams. Check camera permissions or scan from a photo.", true);
    return;
  } finally { if (id === scanId) cameraBusy(false); }
  if (id !== scanId || !scanner.open) return;
  note(byId("scan-status"), "Choose a webcam to start scanning.");
}

function cameraError(name) {
  note(byId("scan-status"), name
    ? "Could not open " + name + ". Check Windows camera access or close the scanner to pick another webcam."
    : "Could not start this webcam. Check camera permissions, choose another webcam, or scan a photo.", true);
}

async function showWebcam(id, deviceId, existing, chosenName) {
  if (startingCamera || !scanner.open) {
    existing?.getTracks().forEach(track => track.stop());
    return;
  }
  cameraBusy(true);
  try {
    const video = { width: { ideal: 1280 }, ...(deviceId
      ? { deviceId: { exact: deviceId } } : { facingMode: { ideal: "environment" } }) };
    const opened = existing ?? await navigator.mediaDevices.getUserMedia({ audio: false, video });
    if (scanId !== id || !scanner.open) {
      opened.getTracks().forEach(track => track.stop());
      return;
    }
    stream = opened;
    camera.srcObject = stream;
    await camera.play();
    if (id !== scanId || !scanner.open) return;
    camera.hidden = false;
    preview.hidden = false;
    guides.hidden = awaitingChoice;
    webcamControls.hidden = true;
    note(byId("scan-status"), scanPrompt());
    let previous = 0;
    const tick = now => {
      if (id !== scanId || !scanner.open) return;
      if (!scanning && !awaitingChoice && camera.videoWidth && now - previous >= 30 && camera.readyState >= 2) {
        previous = now;
        deliver(decode(camera, camera.videoWidth, camera.videoHeight));
      }
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  } catch {
    if (id === scanId && scanner.open) {
      stream?.getTracks().forEach(track => track.stop());
      stream = camera.srcObject = null;
      cameraError(chosenName);
    }
  } finally { if (id === scanId) cameraBusy(false); }
}
startWebcam.onclick = () => showWebcam(scanId, webcam.value);
findWebcams.onclick = () => findCameraLabels(scanId);
scanner.addEventListener("close", () => {
  scanId++;
  cameraBusy(false);
  handler = null;
  clearScanAction();
  const cancel = onStop;
  onStop = null;
  stream?.getTracks().forEach(track => track.stop());
  stream = camera.srcObject = null;
  camera.hidden = preview.hidden = guides.hidden = true;
  cancel?.();
});
byId("scan-close").onclick = () => scanner.close();
scanImage.onchange = async event => {
  const file = event.target.files[0];
  event.target.value = "";
  if (!file) return;
  const id = scanId;
  const url = URL.createObjectURL(file), image = new Image();
  try {
    image.src = url;
    await image.decode();
    if (id !== scanId || !scanner.open) return;
    const text = decode(image, image.naturalWidth, image.naturalHeight);
    if (!text) throw new Error("No QR code found in that photo.");
    await deliver(text);
  } catch (error) {
    if (id === scanId && scanner.open) note(byId("scan-status"), error.message, true);
  } finally { URL.revokeObjectURL(url); }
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
  return btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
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
function parseTransferCode(text) {
  const setup = text.startsWith("MOLOSTART:");
  if (text.length > 2400) throw new Error("This QR transfer frame is too large.");
  const frame = JSON.parse(text.slice(setup ? 10 : 6));
  if (!frame || (!setup && frame.t !== "m" && frame.t !== "c")) {
    throw new Error("This QR transfer frame is invalid.");
  }
  return { setup, frame };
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
  async function stopScanning() {
    clearInterval(run);
    run = null;
    repairButton.hidden = true;
    const interrupted = receive;
    receive = null;
    if (interrupted && !interrupted.finished) {
      try {
        await interrupted.sink.discard();
        interrupted.row.finish("Scan canceled");
      } catch (error) { interrupted.row.finish(error.message, true); }
    }
  }
  async function acceptChunk(frame, current) {
    if (receive !== current || current.finished || frame.t !== "c" || frame.id !== current.manifest.id ||
        !Number.isSafeInteger(frame.index) || frame.index < 0 || frame.index >= chunks(current.manifest) ||
        current.seen.has(frame.index)) return;
    if (typeof frame.data !== "string" || frame.data.length > 800) throw new Error("Invalid QR chunk.");
    const offset = frame.index * current.manifest.chunk_bytes;
    const bytes = Uint8Array.from(atob(frame.data.replaceAll("-", "+").replaceAll("_", "/")), c => c.charCodeAt(0));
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
    } catch (error) {
      await current.sink.discard();
      current.row.finish(error.message, true);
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
      if (!current.writing && await verify(current) && receive === current && scanner.open) scanner.close();
    } catch { /* The QR stream can fill the same missing chunks. */ }
    finally { current.repairing = false; }
  }
  repairButton.onclick = repair;
  async function accept({ setup, frame }) {
    if (!receive && (setup || frame.t === "m")) {
      const manifest = manifestFrom(frame);
      const sink = await makeSink();
      if (!scanner.open) { await sink.discard(); return false; }
      const repairAddress = manifest.repair && resolveRepair(manifest.repair);
      const row = activity(manifest.name);
      receive = { manifest, sink, row, repair: repairAddress, bytes: 0, seen: new ChunkMap(), firstMissing: 0, lastRead: 0 };
      row.update(0, manifest.bytes, true);
      row.actions.append(Object.assign(document.createElement("button"), { type: "button", textContent: "Cancel", onclick: () => scanner.close() }));
      const manualStart = "Ready to receive " + manifest.name + ". Start playback on the sender.";
      note(byId("scan-status"), setup
        ? (repairAddress ? "Starting playback on the sender…" : manualStart)
        : "Receiving " + manifest.name + ". Waiting for the remaining frames…");
      if (repairAddress) {
        repairButton.hidden = false;
        nextRepair = performance.now() + 3800;
        const current = receive;
        if (setup) {
          fetch(new URL("start", repairAddress), { method: "POST", signal: AbortSignal.timeout(6000) })
            .then(response => { if (!response.ok) throw new Error("Could not start playback."); })
            .catch(() => {
              if (scanner.open && receive === current && !current.bytes && !current.finished) {
                note(byId("scan-status"), manualStart);
              }
            });
        }
        run = setInterval(() => { if (performance.now() >= nextRepair) repair(); }, 1800);
      }
    }
    const current = receive;
    if (!current) {
      note(byId("scan-status"), "Offline transfer detected. Waiting for file details…");
      return false;
    }
    current.writing = true;
    try { if (!setup) await acceptChunk(frame, current); }
    finally { current.writing = false; }
    return !current.repairing && await verify(current);
  }
  return {
    scan(text) {
      const code = parseTransferCode(text);
      if (receive) return accept(code);
      if (!code.setup && code.frame.t === "c") {
        note(byId("scan-status"), "Offline transfer detected. Keep the camera on the looping QR for file details.");
        return false;
      }
      const { name } = manifestFrom(code.frame);
      offerScanAction(`Receive ${name}? Keep the camera on the sender’s screen.`, "Receive file", () => accept(code));
      return false;
    },
    stop: stopScanning,
    receiving: () => Boolean(receive),
  };
}
