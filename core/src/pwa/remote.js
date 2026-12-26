import { byId } from "./transfers.js";

const dialog = byId("browser-remote");
const screen = byId("remote-screen");
const display = byId("remote-display");
const status = byId("remote-screen-status");
const canvas = screen.getContext("2d");
const mouseButtons = ["left", "middle", "right"];
const keys = {
  Backspace: 8, Tab: 9, Enter: 13, Pause: 19, CapsLock: 20, Escape: 27, Space: 32,
  PageUp: 33, PageDown: 34, End: 35, Home: 36, ArrowLeft: 37, ArrowUp: 38,
  ArrowRight: 39, ArrowDown: 40, Insert: 45, Delete: 46, MetaLeft: 91, MetaRight: 92,
  ContextMenu: 93, NumpadMultiply: 106, NumpadAdd: 107, NumpadSubtract: 109,
  NumpadDecimal: 110, NumpadDivide: 111, NumLock: 144, ScrollLock: 145,
  ShiftLeft: 160, ShiftRight: 161, ControlLeft: 162, ControlRight: 163, AltLeft: 164, AltRight: 165,
  Semicolon: 186, Equal: 187, Comma: 188, Minus: 189, Period: 190, Slash: 191,
  Backquote: 192, BracketLeft: 219, Backslash: 220, BracketRight: 221, Quote: 222, IntlBackslash: 226,
};
const extended = /^(?:Arrow|Meta|Page)|^(?:End|Home|Insert|Delete|ContextMenu|ControlRight|AltRight|NumLock|NumpadDivide|NumpadEnter)$/;
let session;

function virtualKey(code) {
  if (/^Key[A-Z]$/.test(code)) return code.charCodeAt(3);
  if (/^Digit[0-9]$/.test(code)) return code.charCodeAt(5);
  if (/^Numpad[0-9]$/.test(code)) return 96 + Number(code.at(-1));
  if (/^F(?:[1-9]|1[0-9]|2[0-4])$/.test(code)) return 111 + Number(code.slice(1));
  return code === "NumpadEnter" ? 13 : keys[code];
}

export function browserRemoteAvailable() {
  return location.protocol === "https:" || location.protocol === "http:" && location.hostname === "127.0.0.1";
}

export function startBrowserRemote(code) {
  if (!browserRemoteAvailable() || dialog.open || session) return false;
  const endpoint = new URL("/app/browser-remote", location.href);
  endpoint.protocol = location.protocol === "https:" ? "wss:" : "ws:";
  const socket = new WebSocket(endpoint);
  socket.binaryType = "blob";
  const current = { socket, input: [], selected: null, enabled: false, waitingFor: 0 };
  session = current;
  display.replaceChildren();
  display.hidden = true;
  screen.hidden = true;
  status.textContent = "Connecting to Windows…";
  dialog.showModal();

  const next = () => {
    clearTimeout(current.deadline);
    current.timer = setTimeout(() => {
      if (session !== current || socket.readyState !== WebSocket.OPEN) return;
      socket.send(JSON.stringify({ screen: current.selected, quality: "balanced", input: current.input.splice(0, 64) }));
      current.deadline = setTimeout(() => stop("Windows stopped responding. Open a new Remote Control link."), 15000);
    }, 42);
  };
  const stop = message => {
    if (session !== current) return;
    session = undefined;
    clearTimeout(current.timer);
    clearTimeout(current.deadline);
    if (socket.readyState === WebSocket.OPEN) socket.send('{"close":true}');
    socket.close();
    screen.hidden = true;
    screen.width = screen.height = 1;
    display.hidden = true;
    status.textContent = message;
  };
  current.stop = stop;
  current.deadline = setTimeout(() => stop("Could not reach Remote Control. Check the link and connection."), 12000);
  socket.onopen = () => socket.send(code);
  socket.onclose = () => stop(screen.hidden
    ? "Could not connect. Open a current link and check that Molo Share is running."
    : "Remote Control ended. Open a new link to reconnect.");
  socket.onmessage = async ({ data }) => {
    if (session !== current) return;
    try {
      if (typeof data === "string") {
        const frame = JSON.parse(data);
        if (frame.error) { stop(frame.error); return; }
        if (frame.ready) { next(); return; }
        if (!Array.isArray(frame.monitors) || !Number.isSafeInteger(frame.jpeg) || frame.jpeg < 0 ||
            frame.jpeg > 4194304 || current.waitingFor) throw new Error();
        const monitors = frame.monitors;
        const choices = JSON.stringify(monitors);
        if (choices !== current.choices) {
          display.replaceChildren(...monitors.map(({ id, name }) => new Option(name, id)));
          current.choices = choices;
        }
        display.value = frame.selected;
        display.hidden = monitors.length < 2;
        if (current.lastDisplay !== frame.selected) {
          current.enabled = false;
          current.input.length = 0;
          current.lastDisplay = frame.selected;
        }
        if (frame.inputUnavailable) {
          current.enabled = false;
          current.input.length = 0;
        }
        const waiting = !frame.unchanged && !frame.jpeg;
        if (waiting) {
          screen.hidden = true;
          current.enabled = false;
        }
        status.textContent = frame.inputUnavailable ? "Windows is blocking remote input."
          : waiting ? "Waiting for the Windows display…" : "";
        current.waitingFor = frame.jpeg;
        current.inputBlocked = frame.inputUnavailable;
        if (!frame.jpeg) next();
      } else {
        if (data.size !== current.waitingFor || !current.waitingFor) throw new Error();
        const image = await createImageBitmap(data);
        try {
          if (current !== session) return;
          if (screen.width !== image.width || screen.height !== image.height) {
            release();
            screen.width = image.width;
            screen.height = image.height;
          }
          canvas.drawImage(image, 0, 0);
          screen.hidden = false;
          current.enabled = !current.inputBlocked;
          current.waitingFor = 0;
          next();
        } finally { image.close(); }
      }
    } catch { stop("The Windows display could not be read. Open a new Remote Control link."); }
  };
  return true;
}

function enqueue(command) {
  if (!session?.enabled) return;
  const input = session.input;
  if (command.type === "move" && input.at(-1)?.type === "move") input.pop();
  if (input.length >= 128) release();
  input.push(command);
}

function release() {
  if (session) session.input.splice(0, session.input.length, { type: "release" });
}

function point(event) {
  const bounds = screen.getBoundingClientRect();
  const clamp = value => Math.max(0, Math.min(1, value));
  return {
    x: clamp((event.clientX - bounds.left) / bounds.width),
    y: clamp((event.clientY - bounds.top) / bounds.height),
  };
}

function pointerButton(event, type) {
  const button = mouseButtons[event.button];
  if (button) enqueue({ type, ...point(event), button });
}

screen.onpointerdown = event => {
  if (!event.isPrimary) return;
  event.preventDefault();
  screen.focus();
  screen.setPointerCapture(event.pointerId);
  pointerButton(event, "down");
};
screen.onpointermove = event => { if (event.isPrimary) enqueue({ type: "move", ...point(event) }); };
screen.onpointerup = event => { if (event.isPrimary) pointerButton(event, "up"); };
screen.onpointercancel = release;
screen.onlostpointercapture = event => {
  if (event.buttons) release();
};
screen.oncontextmenu = event => event.preventDefault();
screen.addEventListener("wheel", event => {
  if (!event.deltaY) return;
  event.preventDefault();
  const steps = Math.sign(-event.deltaY);
  enqueue({ type: "wheel", ...point(event), steps });
}, { passive: false });

function keyboard(event, down) {
  const vk = virtualKey(event.code);
  if (!vk || !session?.enabled) return;
  event.preventDefault();
  enqueue({ type: "key_event", vk, extended: extended.test(event.code), down });
}
screen.onkeydown = event => keyboard(event, true);
screen.onkeyup = event => keyboard(event, false);
screen.onblur = release;
window.addEventListener("blur", release);
document.addEventListener("visibilitychange", () => { if (document.hidden) release(); });
window.addEventListener("pagehide", () => session?.stop(""));
display.onchange = () => {
  if (session) {
    release();
    session.enabled = false;
    session.selected = display.value;
  }
};
byId("remote-browser-close").onclick = () => dialog.close();
dialog.addEventListener("close", () => session?.stop(""));
