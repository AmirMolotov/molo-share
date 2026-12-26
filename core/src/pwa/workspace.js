import { activity, amount, byId, button, note, readSetting, safeName, saveSetting } from "./transfers.js";

const speed = rate => rate === null || rate === undefined ? "No speed measured yet" : amount(rate) + "/s last transfer";

export function setupWorkspace(deviceName, deviceId, owner, launchMember, notifyFile) {
  const panel = byId("workspace-tools"), empty = byId("workspace-empty");
  const status = byId("workspace-status"), graphStatus = byId("workspace-graph-status");
  const recipient = byId("workspace-recipient"), input = byId("workspace-file");
  let session, direct = false, pickedGroup, sending = false;
  let devices = [], files = [], topology, topologyJSON = "", notifications = [];
  let started = false, seen = new Set();
  let requestedDirect;

  const url = (suffix, current = session) => new URL("workspace/" + suffix, current.base);
  const credentials = current => ({
    ...(current.key && { "X-Molo-Member": current.key }),
    ...(owner && { "X-Molo-Owner": owner }),
  });
  async function request(suffix, current, options = {}) {
    const response = await fetch(url(suffix, current), {
      ...options,
      headers: { ...credentials(current), ...options.headers },
      signal: AbortSignal.timeout(8000),
    });
    if (!response.ok) throw new Error(await response.text() || "Workspace unavailable.");
    return response;
  }

  function remember(base) {
    if (session?.base.href === base?.href) return;
    if (session) {
      clearTimeout(session.timer);
      session.request?.abort();
    }
    session = base?.pathname.startsWith("/s/") ? {
      base, key: null, id: null,
      notified: new Set(readSetting("molo-direct-notified:" + base.pathname, "").split(",").filter(Boolean)),
    } : undefined;
    devices = [];
    files = [];
    topology = undefined;
    topologyJSON = "";
    notifications = [];
    seen = new Set();
    pickedGroup = undefined;
    requestedDirect = undefined;
    started = false;
    sending = false;
    panel.hidden = !session;
    empty.hidden = Boolean(session);
    byId("workspace-relay-form").hidden = true;
    byId("workspace-graph").replaceChildren();
    byId("workspace-notifications").replaceChildren();
    note(status);
    note(graphStatus);
    renderFiles();
    renderDevices();
    renderRecipients();
  }

  async function enter() {
    const current = session;
    if (!current) return;
    if (current.active) {
      if (current.id && !byId("party-workspace").hidden
          && (!current.lastGraph || Date.now() - current.lastGraph >= 5000)) refreshGraph(current);
      return current.joining;
    }
    current.active = true;
    current.joining = joinWorkspace(current);
    await current.joining;
  }

  async function joinWorkspace(current) {
    try {
      const storage = "molo-workspace:" + current.base.pathname;
      current.key = owner ? null : launchMember || readSetting(storage);
      launchMember = null;
      const response = await request("join", current, {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-Molo-Device": deviceId },
        body: JSON.stringify({ name: owner ? "Host · " + deviceName : deviceName }),
      });
      const member = await response.json();
      if (session !== current) return;
      current.key = member.key;
      current.id = member.id;
      if (!owner) saveSetting(storage, member.key);
      note(status);
      await poll(current);
    } catch (error) {
      if (session !== current) return;
      current.active = false;
      note(status, error.message, true);
    }
  }

  async function poll(current) {
    try {
      const snapshot = await (await request("state", current)).json();
      if (session !== current) return;
      devices = snapshot.devices;
      files = snapshot.files;
      current.canLink = snapshot.can_link;
      byId("workspace-relay-form").hidden = !current.canLink;
      let updatedNotices = false;
      for (const file of files) {
        if (seen.has(file.id)) continue;
        seen.add(file.id);
        if (file.sender_id === current.id) continue;
        const incoming = file.recipient === current.id;
        const message = file.sender + (incoming ? " sent you " : " shared ") + file.name;
        notifications.unshift({ message, id: incoming ? file.id : null });
        if (incoming && !current.notified.has(file.id)) {
          current.notified.add(file.id);
          updatedNotices = true;
          notifyFile(message, file.id, current.base.pathname).catch(() => {});
        } else if (started && !incoming) notifyFile(message, null, current.base.pathname).catch(() => {});
      }
      if (updatedNotices) saveSetting("molo-direct-notified:" + current.base.pathname, [...current.notified].slice(-256).join(","));
      started = true;
      notifications = notifications.slice(0, 20);
      const feed = byId("workspace-notifications");
      const signature = JSON.stringify(notifications);
      if (feed.dataset.signature !== signature) {
        feed.dataset.signature = signature;
        feed.replaceChildren(...notifications.map(({ message, id }) => {
          const li = document.createElement("li");
          if (id) li.append(button(message, () => openDirect(id)));
          else li.textContent = message;
          return li;
        }));
      }
      renderFiles();
      focusDirect();
      renderDevices();
      renderRecipients();
      if (!byId("party-workspace").hidden
          && (!current.lastGraph || Date.now() - current.lastGraph >= 5000)) refreshGraph(current);
    } catch (error) {
      if (session === current) note(status, error.message, true);
    } finally {
      if (session === current) current.timer = setTimeout(() => poll(current), 3000);
    }
  }

  function workspaceMode(value) {
    direct = value;
    for (const [id, selected] of [["send-all", !direct], ["send-direct", direct]]) {
      const control = byId(id);
      control.classList.toggle("primary", selected);
      control.setAttribute("aria-pressed", selected);
    }
    byId("workspace-file-heading").textContent = direct ? "Direct files" : "Shared files";
    byId("workspace-send-label").textContent = direct ? "Send a file" : "Share a file";
    byId("workspace-recipient-label").hidden = !direct;
    renderFiles();
    renderRecipients();
  }
  byId("send-all").onclick = () => workspaceMode(false);
  byId("send-direct").onclick = () => workspaceMode(true);

  function focusDirect() {
    if (!requestedDirect || !direct || byId("party-workspace").hidden) return;
    const target = byId("workspace-files").querySelector('[data-file="' + CSS.escape(requestedDirect) + '"]');
    if (!target) return;
    requestedDirect = undefined;
    target.scrollIntoView({ block: "nearest" });
    target.focus({ preventScroll: true });
  }

  function openDirect(id) {
    requestedDirect = id;
    workspaceMode(true);
    focusDirect();
  }

  function renderFiles() {
    const existing = document.activeElement?.dataset.file;
    const root = byId("workspace-files");
    const rows = [...files].reverse().filter(file => Boolean(file.recipient) === direct).map(file => {
      const item = document.createElement("li"), text = document.createElement("span");
      text.textContent = file.name + " · " + amount(file.bytes) + " · " + file.sender;
      const save = button("Save", () => saveFile(file));
      save.dataset.file = file.id;
      save.setAttribute("aria-label", "Save " + file.name);
      item.append(text, save);
      return item;
    });
    if (!rows.length) {
      const li = document.createElement("li");
      li.textContent = direct ? "Direct files will appear here." : "Files shared with everyone will appear here.";
      rows.push(li);
    }
    const signature = JSON.stringify([direct, files.map(file => file.id)]);
    if (root.dataset.signature === signature) return;
    root.dataset.signature = signature;
    root.replaceChildren(...rows);
    if (existing) root.querySelector('[data-file="' + CSS.escape(existing) + '"]')?.focus({ preventScroll: true });
  }

  function renderDevices() {
    const root = byId("workspace-devices");
    root.replaceChildren(...devices.map(device => {
      const item = document.createElement("li"), name = document.createElement("strong"), detail = document.createElement("span");
      name.textContent = device.name + (device.id === session?.id ? " · You" : "");
      const shared = files.filter(file => !file.recipient && file.sender_id === device.id).map(file => file.name);
      detail.textContent = "LAN · " + (device.can_receive ? speed(device.rate) : "Browsing files") +
        (shared.length ? " · Shared " + shared.join(", ") : "");
      item.append(name, detail);
      return item;
    }));
  }

  async function saveFile(file) {
    const current = session;
    try {
      const response = await request("files/" + file.id + "/ticket", current, { method: "POST" });
      const { ticket } = await response.json();
      if (session !== current) return;
      const link = document.createElement("a");
      link.href = url("save/" + ticket, current).href;
      link.download = file.name;
      document.body.append(link);
      link.click();
      link.remove();
    } catch (error) { if (session === current) note(status, error.message, true); }
  }

  function renderRecipients() {
    const selected = recipient.value;
    const options = [new Option("Choose a device", "")];
    const add = (list, path, group) => {
      if (pickedGroup !== undefined && pickedGroup !== path.join(",")) return;
      for (const device of list) {
        if (device.id === session?.id || !device.can_receive) continue;
        options.push(new Option(group ? device.name + " · " + group : device.name, path.join(",") + "|" + device.id));
      }
    };
    add(devices, [], "");
    const follow = (group, path, seenGroups = new Set()) => {
      if (!group || seenGroups.has(group.id)) return;
      const visited = new Set([...seenGroups, group.id]);
      for (const edge of group?.links || []) {
        if (!edge.group || visited.has(edge.group.id)) continue;
        const route = [...path, edge.id];
        add(edge.group.devices, route, edge.group.name);
        follow(edge.group, route, visited);
      }
    };
    follow(topology, []);
    const signature = JSON.stringify(options.map(option => [option.text, option.value]));
    if (recipient.dataset.signature !== signature) {
      recipient.dataset.signature = signature;
      recipient.replaceChildren(...options);
      recipient.value = options.some(option => option.value === selected) ? selected : "";
    }
    input.disabled = sending || !session?.id || (direct && !recipient.value);
  }
  recipient.onchange = renderRecipients;

  function sendFile(file, target = "", via = "") {
    const current = session;
    if (!current?.id) throw new Error("Join the sharing party to share files.");
    if (sending) throw new Error("A file is already being sent.");
    const endpoint = url("files", current);
    endpoint.searchParams.set("name", safeName(file.name));
    if (target) endpoint.searchParams.set("recipient", target);
    if (via) endpoint.searchParams.set("via", via);
    const row = activity(file.name);
    const upload = new XMLHttpRequest();
    current.request = upload;
    upload.open("POST", endpoint);
    for (const [header, value] of Object.entries(credentials(current))) upload.setRequestHeader(header, value);
    upload.setRequestHeader("Content-Type", "application/octet-stream");
    row.actions.append(button("Cancel", () => upload.abort()));
    row.update(0, file.size, true);
    upload.upload.onprogress = event => row.update(event.loaded, file.size);
    upload.onload = () => row.finish(upload.status === 201
      ? (target ? "Delivered to device" : "Available in Shared")
      : upload.responseText || "Could not send this file.", upload.status !== 201);
    upload.onerror = () => row.finish("Could not reach the workspace.", true);
    upload.onabort = () => row.finish("Canceled");
    const finished = new Promise(resolve => upload.onloadend = () => {
      resolve();
      if (session !== current) return;
      current.request = null;
      sending = false;
      renderRecipients();
    });
    sending = true;
    renderRecipients();
    upload.send(file);
    return finished;
  }
  input.onchange = async () => {
    const file = input.files[0];
    input.value = "";
    if (!file || (direct && !recipient.value)) return;
    const [via, target] = direct ? recipient.value.split("|") : ["", ""];
    try { await sendFile(file, target, via); }
    catch (error) { note(status, error.message, true); }
  };

  async function refreshGraph(current) {
    current.lastGraph = Date.now();
    const requestId = current.graphRequest = (current.graphRequest || 0) + 1;
    try {
      const next = await (await request("graph", current)).json();
      if (session !== current || current.graphRequest !== requestId) return;
      const signature = JSON.stringify(next);
      if (signature === topologyJSON) return;
      topology = next;
      topologyJSON = signature;
      renderGraph();
      renderRecipients();
    } catch (error) {
      if (session === current && current.graphRequest === requestId) note(graphStatus, error.message, true);
    }
  }

  function renderGraph() {
    const root = byId("workspace-graph");
    if (!topology) return;
    const fingerprint = document.activeElement?.dataset.group;
    const selectGroup = (group, path) => {
      const key = path.join(",");
      const node = button(group.name + " · " + group.devices.length + " devices", () => {
        pickedGroup = pickedGroup === key ? undefined : key;
        workspaceMode(true);
        renderGraph();
        recipient.focus();
      });
      node.dataset.group = key;
      node.setAttribute("aria-pressed", String(pickedGroup === key));
      return node;
    };
    const showDevices = (group, path) => {
      const list = document.createElement("ul");
      for (const device of group.devices) {
        const item = document.createElement("li"), detail = document.createElement("span");
        const pick = button(device.name + (device.id === session?.id ? " · You" : ""), () => {
          pickedGroup = path.join(",");
          workspaceMode(true);
          recipient.value = pickedGroup + "|" + device.id;
          renderRecipients();
          recipient.focus();
        });
        pick.disabled = !device.can_receive || device.id === session?.id;
        detail.textContent = " · LAN · " + speed(device.rate);
        item.append(pick, detail);
        list.append(item);
      }
      return list;
    };
    const branch = (group, path = [], seenGroups = new Set()) => {
      const visited = new Set([...seenGroups, group.id]);
      const list = document.createElement("ul");
      for (const edge of group.links) {
        const item = document.createElement("li"), details = document.createElement("p");
        details.className = "quiet";
        details.textContent = "LAN relay · " + (edge.group ? speed(edge.rate) : "Group unavailable");
        item.append(details);
        if (edge.group && !visited.has(edge.group.id)) {
          const via = [...path, edge.id];
          item.append(selectGroup(edge.group, via), showDevices(edge.group, via), branch(edge.group, via, visited));
        } else {
          const host = document.createElement("span");
          host.textContent = edge.group ? edge.group.name + " · Already on this route" : edge.label;
          item.append(host);
        }
        if (!path.length && session?.canLink) {
          item.append(button("Unlink", async () => {
            const current = session;
            try {
              await request("relays/" + edge.id, current, { method: "DELETE" });
              pickedGroup = undefined;
              await refreshGraph(current);
            } catch (error) { if (session === current) note(graphStatus, error.message, true); }
          }));
        }
        list.append(item);
      }
      return list;
    };
    root.replaceChildren(selectGroup(topology, []), showDevices(topology, []), branch(topology));
    if (fingerprint !== undefined) root.querySelector('[data-group="' + CSS.escape(fingerprint) + '"]')?.focus({ preventScroll: true });
  }

  byId("workspace-relay-form").onsubmit = async event => {
    event.preventDefault();
    const current = session;
    const field = byId("workspace-relay-link");
    try {
      await request("relays", current, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ link: field.value }),
      });
      if (session !== current) return;
      field.value = "";
      note(graphStatus, "Group linked.");
      await refreshGraph(current);
    } catch (error) { if (session === current) note(graphStatus, error.message, true); }
  };
  async function shareFiles(selected) {
    const current = session;
    await enter();
    for (const file of selected) {
      if (session !== current) return;
      await sendFile(file);
    }
  }
  return { remember, enter, shareFiles, openDirect };
}
