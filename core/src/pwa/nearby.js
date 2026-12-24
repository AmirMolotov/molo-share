import { activity, amount, byId, button, makeSink, note, received, safeName } from "./transfers.js";
import { drawCode, scanQr } from "./optical.js";

const prefix = "MOLOPEER:";
const packetBytes = 32 * 1024;
const highWater = 384 * 1024;
const sendControl = (channel, value) => channel.send(JSON.stringify(value));

async function encode(description) {
  const json = JSON.stringify({ type: description.type, sdp: description.sdp });
  if (!("CompressionStream" in globalThis)) return prefix + json;
  const stream = new Blob([json]).stream().pipeThrough(new CompressionStream("deflate"));
  const compressed = new Uint8Array(await new Response(stream).arrayBuffer());
  return prefix + "~" + btoa(Array.from(compressed, value => String.fromCharCode(value)).join(""));
}
async function decode(text) {
  if (!text.startsWith(prefix) || text.length > 32_000) throw new Error("Use a Molo Share browser invite or answer.");
  let json = text.slice(prefix.length);
  if (json.startsWith("~")) {
    const bytes = Uint8Array.from(atob(json.slice(1)), c => c.charCodeAt(0));
    const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("deflate"));
    const reader = stream.getReader(), chunks = [];
    let length = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      length += value.length;
      if (length > 32_000) { await reader.cancel(); throw new Error("This code is too large."); }
      chunks.push(value);
    }
    json = await new Blob(chunks).text();
  }
  const description = JSON.parse(json);
  if (!["offer", "answer"].includes(description.type) ||
      typeof description.sdp !== "string" || !description.sdp.startsWith("v=0")) {
    throw new Error("This invite is invalid.");
  }
  return description;
}
async function prepareLocal(connection, description) {
  await connection.setLocalDescription(description);
  if (connection.iceGatheringState !== "complete") {
    await new Promise(resolve => {
      const change = () => { if (connection.iceGatheringState === "complete") finish(); };
      const timer = setTimeout(finish, 4500);
      function finish() {
        clearTimeout(timer);
        connection.removeEventListener("icegatheringstatechange", change);
        resolve();
      }
      connection.addEventListener("icegatheringstatechange", change);
      change();
    });
  }
  return encode(connection.localDescription);
}
async function waitForBuffer(channel) {
  while (channel.bufferedAmount > highWater) {
    if (channel.readyState !== "open") throw new Error("The other device disconnected.");
    await new Promise(resolve => setTimeout(resolve, 28));
  }
}

export function setupNearby(openSaved) {
  const available = Boolean(window.RTCPeerConnection && window.isSecureContext && window.indexedDB);
  const status = byId("peer-status");
  let active;
  if (!available) {
    byId("peer-create").disabled = byId("peer-scan").disabled = true;
    byId("peer-form").hidden = true;
    note(byId("peer-note"), "Direct browser transfers require trusted HTTPS and local storage.");
    return;
  }

  function showCode(code, message) {
    byId("peer-copy-label").hidden = false;
    byId("peer-copy").value = code;
    try {
      drawCode(byId("peer-code"), code);
      byId("peer-code").hidden = false;
    } catch { byId("peer-code").hidden = true; }
    note(status, message);
  }
  function fail(state, message) {
    if (active !== state) return;
    active = null;
    state.connection.close();
    state.incoming?.sink.discard();
    state.incoming?.row.finish(message, true);
    state.outgoing?.row.finish(message, true);
    byId("peer-send").hidden = true;
    byId("peer-code").hidden = byId("peer-copy-label").hidden = true;
    note(status, message, true);
  }
  function connect() {
    if (active) fail(active, "Connection replaced.");
    const connection = new RTCPeerConnection({ iceServers: [] });
    const state = { connection, queue: Promise.resolve() };
    active = state;
    connection.ondatachannel = event => attach(state, event.channel);
    connection.onconnectionstatechange = () => {
      if (["failed", "closed"].includes(connection.connectionState)) fail(state, "The nearby connection ended. Pair again to reconnect.");
    };
    return state;
  }
  function attach(state, channel) {
    state.channel = channel;
    channel.binaryType = "arraybuffer";
    channel.onopen = () => {
      if (state !== active) return;
      byId("peer-send").hidden = false;
      byId("peer-file").disabled = false;
      byId("peer-code").hidden = byId("peer-copy-label").hidden = true;
      note(status, "Connected. Either device can send a file.");
    };
    channel.onclose = () => fail(state, "The nearby connection ended.");
    channel.onmessage = event => {
      state.queue = state.queue.then(() => handleMessage(state, event.data))
        .catch(error => fail(state, error.message));
    };
  }
  async function handleMessage(state, data) {
    if (state !== active) return;
    let incoming = state.incoming;
    if (typeof data !== "string") {
      if (!(data instanceof ArrayBuffer) || !incoming || data.byteLength > packetBytes ||
          incoming.bytes + data.byteLength > incoming.size) throw new Error("The sender provided an invalid file chunk.");
      await incoming.sink.write(data);
      incoming.bytes += data.byteLength;
      incoming.row.update(incoming.bytes, incoming.size);
      return;
    }
    if (data.length > 4096) throw new Error("Invalid transfer information.");
    const message = JSON.parse(data);
    if (message.t === "file") {
      if (incoming || typeof message.name !== "string" || !Number.isSafeInteger(message.size) || message.size < 0) {
        throw new Error("Invalid file information.");
      }
      const name = safeName(message.name);
      const sink = await makeSink();
      if (state !== active) { await sink.discard(); return; }
      incoming = state.incoming = { name, size: message.size, bytes: 0, sink, row: activity(name) };
      incoming.row.update(0, incoming.size, true);
      incoming.row.actions.append(button("Cancel", () => fail(state, "Transfer canceled.")));
      sendControl(state.channel, { t: "ready" });
    } else if (message.t === "end" && incoming && incoming.bytes === incoming.size) {
      const record = await incoming.sink.complete(incoming.name);
      received(record, incoming.row, openSaved);
      state.incoming = null;
      sendControl(state.channel, { t: "done" });
    } else if (message.t === "ready" && state.outgoing && !state.outgoing.started) {
      state.outgoing.started = true;
      sendFile(state).catch(error => fail(state, error.message));
    } else if (message.t === "done" && state.outgoing?.ended) {
      state.outgoing.row.finish(amount(state.outgoing.file.size) + " · Received by the other device");
      state.outgoing = null;
      byId("peer-file").disabled = false;
    } else {
      throw new Error("The transfer ended unexpectedly.");
    }
  }
  async function sendFile(state) {
    const { file, row } = state.outgoing;
    const channel = state.channel;
    for (let offset = 0; offset < file.size; offset += packetBytes) {
      await waitForBuffer(channel);
      if (state !== active) return;
      const block = await file.slice(offset, offset + packetBytes).arrayBuffer();
      channel.send(block);
      row.update(offset + block.byteLength, file.size);
    }
    state.outgoing.ended = true;
    sendControl(channel, { t: "end" });
  }
  byId("peer-file").onchange = event => {
    const file = event.target.files[0];
    event.target.value = "";
    if (!file || active?.channel?.readyState !== "open" || active.outgoing) return;
    const state = active, row = activity(file.name);
    state.outgoing = { file, row };
    event.target.disabled = true;
    row.update(0, file.size, true);
    row.actions.append(button("Cancel", () => {
      fail(state, "Transfer canceled.");
      event.target.disabled = false;
    }));
    try { sendControl(state.channel, { t: "file", name: safeName(file.name), size: file.size }); }
    catch (error) { fail(state, error.message); }
  };
  async function accept(text) {
    const description = await decode(text.trim());
    if (description.type === "offer") {
      const state = connect(), connection = state.connection;
      try {
        await connection.setRemoteDescription(description);
        const answer = await prepareLocal(connection, await connection.createAnswer());
        if (state === active) showCode(answer, "Show or send this answer to the device that created the invite.");
      } catch (error) { fail(state, error.message); }
    } else {
      if (!active || active.connection.signalingState !== "have-local-offer") throw new Error("Create an invite before accepting its answer.");
      await active.connection.setRemoteDescription(description);
      note(status, "Connecting over Wi‑Fi…");
    }
    return true;
  }
  byId("peer-create").onclick = async () => {
    const state = connect(), connection = state.connection;
    byId("peer-file").disabled = false;
    note(status, "Preparing invite…");
    try {
      attach(state, connection.createDataChannel("molo-share"));
      const invite = await prepareLocal(connection, await connection.createOffer());
      if (state === active) showCode(invite, "Show or send this invite to the other device, then use its answer.");
    } catch (error) { fail(state, error.message); }
  };
  byId("peer-scan").onclick = () => scanQr("Scan nearby code", accept);
  byId("peer-form").onsubmit = async event => {
    event.preventDefault();
    try {
      await accept(byId("peer-input").value);
      byId("peer-input").value = "";
    } catch (error) { note(status, error.message, true); }
  };
}
