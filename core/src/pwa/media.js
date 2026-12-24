import { byId } from "./transfers.js";

const viewer = byId("viewer"), video = byId("video"), photos = byId("photos"), controls = byId("video-controls");
const seek = byId("seek"), preview = new Image(), previewTime = byId("preview-time");
preview.id = "seek-frame";
preview.alt = "";
preview.hidden = true;
previewTime.before(preview);
const stage = byId("media-stage"), reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
let source, gallery = [], index = 0, pages = [], zoom = 1, panX = 0, panY = 0;
let offset = 0, slide, pointers = new Map(), dragStart, previousPinch, lastPhotoTap = 0;
let scrub = false, resume = false, previewTimer, previewVersion = 0, burst = null, jumpTimer;
let previewRequest, previewTarget, previewBusy = false, frameUrl, cleanup, viewerHistory = false;

const time = value => {
  const seconds = Math.max(0, Math.floor(value || 0));
  const minutes = Math.floor(seconds / 60);
  return (minutes >= 60 ? Math.floor(minutes / 60) + ":" + String(minutes % 60).padStart(2, "0") : minutes)
    + ":" + String(seconds % 60).padStart(2, "0");
};
const clamp = (value, min, max) => Math.min(max, Math.max(min, value));
const reveal = (id, show) => byId(id).hidden = !show;

const previews = [];
let decoding = 0;
export function videoThumbnail(url) {
  return new Promise(resolve => {
    previews.push({ url, resolve });
    decodeThumbnail();
  });
}
function decodeThumbnail() {
  if (decoding >= 2 || !previews.length) return;
  const { url, resolve } = previews.shift();
  decoding++;
  const player = document.createElement("video");
  player.muted = player.playsInline = true;
  player.preload = "auto";
  let done = false;
  const timer = setTimeout(() => finish(null), 6000);
  function finish(data) {
    if (done) return;
    done = true;
    clearTimeout(timer);
    player.removeAttribute("src");
    player.load();
    resolve(data);
    decoding--;
    decodeThumbnail();
  }
  function capture() {
    try {
      if (!player.videoWidth || !player.videoHeight) return finish(null);
      const factor = 192 / Math.max(player.videoWidth, player.videoHeight);
      const frame = document.createElement("canvas");
      frame.width = Math.max(1, Math.round(player.videoWidth * factor));
      frame.height = Math.max(1, Math.round(player.videoHeight * factor));
      frame.getContext("2d").drawImage(player, 0, 0, frame.width, frame.height);
      finish(frame.toDataURL("image/jpeg", .78));
    } catch { finish(null); }
  }
  player.addEventListener("loadeddata", () => {
    const position = Math.min(20, player.duration / 5);
    if (position > .1) player.currentTime = position;
    else capture();
  }, { once: true });
  player.addEventListener("seeked", capture, { once: true });
  player.addEventListener("error", () => finish(null), { once: true });
  player.src = url;
  player.load();
}

export function openViewer(items, at, onClose) {
  if (viewer.open) viewer.close();
  source = items[at];
  if (!source) return;
  cleanup = onClose;
  byId("viewer-title").textContent = source.name;
  byId("viewer-download").href = source.download || source.src;
  byId("viewer-download").download = source.name;
  reveal("viewer-error", false);
  reveal("video", source.video);
  reveal("video-controls", source.video);
  reveal("photos", !source.video);
  reveal("fullscreen", source.video);
  byId("jump").hidden = true;
  history.pushState({ moloViewer: true }, "");
  viewerHistory = true;
  viewer.showModal();
  if (source.video) {
    seek.max = seek.value = 0;
    byId("elapsed").textContent = byId("duration").textContent = "0:00";
    video.src = source.src;
    video.play().catch(() => {});
  } else {
    gallery = items;
    index = at;
    mountPhotos();
  }
}
viewer.addEventListener("close", () => {
  video.pause();
  video.removeAttribute("src");
  video.load();
  stopPreview();
  slide?.cancel();
  slide = null;
  photos.replaceChildren();
  pages = [];
  gallery = [];
  pointers.clear();
  scrub = false;
  burst = null;
  cleanup?.();
  cleanup = null;
  if (viewerHistory && history.state?.moloViewer) history.back();
  viewerHistory = false;
});
window.addEventListener("popstate", () => {
  if (viewer.open) {
    viewerHistory = false;
    viewer.close();
  }
});
byId("viewer-close").onclick = () => viewer.close();

function mountPhotos() {
  const current = new Map(pages.map(page => [page.index, page]));
  pages = [index - 1, index, index + 1].filter(at => gallery[at]).map(at => {
    if (current.has(at)) return current.get(at);
    const node = document.createElement("div");
    const image = new Image();
    image.alt = gallery[at].name;
    image.draggable = false;
    image.src = gallery[at].src;
    image.onerror = () => { if (index === at && viewer.open) reveal("viewer-error", true); };
    node.append(image);
    return { index: at, node, image };
  });
  photos.replaceChildren(...pages.map(page => page.node));
  offset = panX = panY = 0;
  zoom = 1;
  for (const page of pages) {
    page.node.ariaHidden = String(page.index !== index);
    page.image.style.transform = "";
  }
  byId("viewer-title").textContent = gallery[index].name;
  byId("viewer-download").href = gallery[index].download || gallery[index].src;
  byId("viewer-download").download = gallery[index].name;
  reveal("viewer-error", false);
  movePhotos(0);
}
function movePhotos(value) {
  offset = value;
  for (const page of pages) page.node.style.transform =
    "translateX(" + ((page.index - index) * photos.clientWidth + offset) + "px)";
}
function zoomPhoto(value, x, y, dx = 0, dy = 0) {
  const image = pages.find(page => page.index === index)?.image;
  if (!image?.naturalWidth) return;
  const bounds = photos.getBoundingClientRect();
  const scale = clamp(value, 1, 5), ratio = scale / zoom;
  const cx = x - bounds.left - bounds.width / 2, cy = y - bounds.top - bounds.height / 2;
  const fit = Math.min(bounds.width / image.naturalWidth, bounds.height / image.naturalHeight);
  const mx = Math.max(0, (fit * image.naturalWidth * scale - bounds.width) / 2);
  const my = Math.max(0, (fit * image.naturalHeight * scale - bounds.height) / 2);
  panX = clamp(cx - (cx - panX) * ratio + dx, -mx, mx);
  panY = clamp(cy - (cy - panY) * ratio + dy, -my, my);
  zoom = scale;
  image.style.transform = "translate(" + panX + "px," + panY + "px) scale(" + scale + ")";
}
function finishSlide(target) {
  if (target === index) movePhotos(0);
  else {
    index = target;
    mountPhotos();
  }
}
function land(target) {
  const finalOffset = (index - target) * photos.clientWidth;
  if (reducedMotion.matches || Math.abs(finalOffset - offset) < 1) return finishSlide(target);
  const start = offset, begin = performance.now();
  const tick = now => {
    const progress = Math.min(1, (now - begin) / 175);
    movePhotos(start + (finalOffset - start) * (1 - (1 - progress) ** 3));
    if (progress === 1) {
      slide = null;
      finishSlide(target);
    } else {
      const request = requestAnimationFrame(tick);
      slide = { cancel: () => cancelAnimationFrame(request) };
    }
  };
  const request = requestAnimationFrame(tick);
  slide = { cancel: () => cancelAnimationFrame(request) };
}
photos.addEventListener("pointerdown", event => {
  slide?.cancel();
  slide = null;
  photos.setPointerCapture(event.pointerId);
  pointers.set(event.pointerId, [event.clientX, event.clientY]);
  if (pointers.size === 1) dragStart = { x: event.clientX, y: event.clientY, offset, time: performance.now(), pinched: false };
  else {
    dragStart.pinched = true;
    previousPinch = null;
    movePhotos(0);
  }
});
photos.addEventListener("pointermove", event => {
  if (!pointers.has(event.pointerId)) return;
  const [oldX, oldY] = pointers.get(event.pointerId);
  const x = event.clientX, y = event.clientY;
  pointers.set(event.pointerId, [x, y]);
  if (pointers.size > 1) {
    const [[ax, ay], [bx, by]] = pointers.values();
    const distance = Math.hypot(ax - bx, ay - by);
    if (previousPinch > 0) zoomPhoto(zoom * distance / previousPinch, (ax + bx) / 2, (ay + by) / 2);
    previousPinch = distance;
  } else if (zoom > 1) {
    zoomPhoto(zoom, x, y, x - oldX, y - oldY);
  } else if (!dragStart.pinched && gallery.length > 1) {
    const dx = x - dragStart.x, dy = y - dragStart.y;
    if (Math.abs(dx) > Math.abs(dy) || offset) {
      let travel = dragStart.offset + dx;
      if ((index === 0 && travel > 0) || (index === gallery.length - 1 && travel < 0)) travel *= .19;
      movePhotos(clamp(travel, -photos.clientWidth, photos.clientWidth));
    }
  }
});
function releasePhoto(event) {
  if (!pointers.delete(event.pointerId) || pointers.size) return;
  const now = performance.now();
  if (offset) {
    const distance = Math.abs(offset);
    const advance = event.type !== "pointercancel" && (distance > photos.clientWidth * .22 ||
      (distance > 35 && distance / (now - dragStart.time) > .45));
    land(clamp(index + (advance ? (offset < 0 ? 1 : -1) : 0), 0, gallery.length - 1));
  } else if (!dragStart.pinched && event.type === "pointerup" && Math.hypot(event.clientX - dragStart.x, event.clientY - dragStart.y) < 10) {
    if (now - lastPhotoTap < 300 && lastPhotoTap) {
      zoomPhoto(zoom > 1 ? 1 : 2.5, event.clientX, event.clientY);
      lastPhotoTap = 0;
    } else lastPhotoTap = now;
  }
}
photos.addEventListener("pointerup", releasePhoto);
photos.addEventListener("pointercancel", releasePhoto);
new ResizeObserver(() => { if (viewer.open && !photos.hidden) movePhotos(0); }).observe(photos);
viewer.addEventListener("keydown", event => {
  if (photos.hidden || !["ArrowLeft", "ArrowRight"].includes(event.key)) return;
  event.preventDefault();
  finishSlide(clamp(index + (event.key === "ArrowRight" ? 1 : -1), 0, gallery.length - 1));
});

function stopPreview() {
  clearTimeout(previewTimer);
  previewTimer = previewTarget = undefined;
  previewVersion++;
  previewRequest?.abort();
  previewBusy = false;
  if (frameUrl) URL.revokeObjectURL(frameUrl);
  frameUrl = null;
  preview.removeAttribute("src");
  preview.hidden = previewTime.hidden = true;
}
function positionVideo(position) {
  if (Number.isFinite(video.duration)) video.currentTime = clamp(position, 0, video.duration);
}
function skip(direction, tapping) {
  if (!Number.isFinite(video.duration)) return;
  const now = performance.now(), steps = [10, 12, 15, 18, 20];
  if (tapping && (!burst || now - burst.last > 320 || burst.direction !== direction)) {
    burst = { direction, last: now, count: 0 };
    return;
  }
  if (!tapping) burst = { direction, last: now, count: 0, origin: video.currentTime, target: video.currentTime };
  if (burst.count === 0) burst.origin = burst.target = video.currentTime;
  burst.last = now;
  burst.target = clamp(burst.target + direction * steps[Math.min(burst.count++, steps.length - 1)], 0, video.duration);
  positionVideo(burst.target);
  const jump = byId("jump"), delta = burst.target - burst.origin;
  jump.textContent = delta === 0 ? (direction > 0 ? "End" : "Start") : (delta > 0 ? "+" : "−") + Number(Math.abs(delta).toFixed(1)) + " s";
  jump.dataset.forward = String(direction > 0);
  jump.hidden = false;
  clearTimeout(jumpTimer);
  jumpTimer = setTimeout(() => jump.hidden = true, 1100);
  if (!tapping) burst = null;
}
let lastVideoTap = 0, lastSide = 0, toggleTimer;
stage.addEventListener("click", event => {
  if (video.hidden || event.target.closest("button,input,.timeline")) return;
  const now = performance.now(), rect = stage.getBoundingClientRect();
  const side = event.clientX - rect.x > rect.width / 2 ? 1 : -1;
  clearTimeout(toggleTimer);
  if (side === lastSide && now - lastVideoTap < 320) {
    if (!burst || burst.direction !== side || now - burst.last > 320) burst = { direction: side, last: lastVideoTap, count: 0 };
    skip(side, true);
  } else {
    toggleTimer = setTimeout(() => controls.hidden = !controls.hidden, 320);
  }
  lastSide = side;
  lastVideoTap = now;
});
byId("play").onclick = () => video.paused ? video.play().catch(() => {}) : video.pause();
byId("rewind").onclick = () => skip(-1, false);
byId("forward").onclick = () => skip(1, false);
function playbackState() {
  byId("play").setAttribute("aria-label", video.paused ? "Play" : "Pause");
  byId("play").dispatchEvent(new CustomEvent("molo-icon", { detail: video.paused ? "play" : "pause", bubbles: true }));
}
video.addEventListener("play", playbackState);
video.addEventListener("pause", playbackState);
video.addEventListener("loadedmetadata", () => {
  if (Number.isFinite(video.duration)) seek.max = video.duration;
  byId("duration").textContent = time(video.duration);
});
video.addEventListener("error", () => { if (viewer.open && video.src) reveal("viewer-error", true); });
video.addEventListener("timeupdate", () => {
  if (scrub) return;
  seek.value = video.currentTime;
  byId("elapsed").textContent = time(video.currentTime);
});
seek.addEventListener("pointerdown", () => {
  scrub = true;
  resume = !video.paused;
  video.pause();
});
seek.addEventListener("input", () => {
  const seconds = Number(seek.value);
  byId("elapsed").textContent = time(seconds);
  if (!scrub) return positionVideo(seconds);
  previewTime.textContent = time(seconds);
  previewTime.hidden = false;
  const track = seek.getBoundingClientRect(), timeline = seek.parentElement.getBoundingClientRect();
  const x = track.left - timeline.left + (seconds / Math.max(1, Number(seek.max))) * track.width;
  seek.parentElement.style.setProperty("--seek-x", clamp(x, 74, Math.max(74, timeline.width - 74)) + "px");
  scheduleFrame(seconds);
});
function scheduleFrame(seconds) {
  previewTarget = seconds;
  if (previewBusy || previewTimer) return;
  previewTimer = setTimeout(() => {
    previewTimer = undefined;
    const position = previewTarget;
    previewTarget = undefined;
    showFrame(position);
  }, 70);
}
async function showFrame(seconds) {
  const version = ++previewVersion;
  previewBusy = true;
  previewRequest = new AbortController();
  try {
    if (!source.frame) throw new Error();
    const at = Math.max(0, Math.min(Math.round(seconds * 1000), Math.ceil(Number(seek.max) * 1000) - 1));
    const response = await fetch(source.frame(at), { signal: previewRequest.signal, cache: "no-store" });
    if (!response.ok || response.headers.get("x-molo-frame-at") !== String(at)) throw new Error();
    const blob = await response.blob();
    if (!scrub || previewVersion !== version) return;
    if (frameUrl) URL.revokeObjectURL(frameUrl);
    frameUrl = URL.createObjectURL(blob);
    preview.src = frameUrl;
    preview.hidden = false;
  } catch {
    if (!scrub || previewVersion !== version) return;
    preview.hidden = true;
    positionVideo(seconds);
  } finally {
    if (previewVersion === version) {
      previewBusy = false;
      if (scrub && previewTarget !== undefined) scheduleFrame(previewTarget);
    }
  }
}
function endSeek() {
  if (!scrub) return;
  scrub = false;
  stopPreview();
  positionVideo(Number(seek.value));
  if (resume) video.play().catch(() => {});
}
window.addEventListener("pointerup", endSeek);
window.addEventListener("pointercancel", endSeek);
byId("fullscreen").onclick = async () => {
  try {
    if (document.fullscreenElement) return await document.exitFullscreen();
    if (video.webkitEnterFullscreen) {
      video.webkitEnterFullscreen();
    } else if (viewer.requestFullscreen) {
      await viewer.requestFullscreen();
      await screen.orientation?.lock?.(video.videoWidth > video.videoHeight ? "landscape" : "portrait");
    }
  } catch { /* Fullscreen and orientation depend on the browser and device. */ }
};
video.addEventListener("webkitendfullscreen", () => { if (viewer.open) viewer.close(); });
