// WebKit versions without createWritable can write to the same OPFS file in a worker.
let access, cursor = 0;
self.onmessage = async ({ data: { id, action, name, bytes, offset } }) => {
  try {
    if (action === "open") {
      const root = await navigator.storage.getDirectory();
      const file = await root.getFileHandle(name);
      access = await file.createSyncAccessHandle();
    } else if (action === "write") {
      const data = new Uint8Array(bytes.buffer ?? bytes, bytes.byteOffset ?? 0, bytes.byteLength);
      const position = offset ?? cursor;
      let written = 0;
      while (written < data.length) {
        const count = access.write(data.subarray(written), { at: position + written });
        if (!count) throw new Error("Could not write the file to browser storage.");
        written += count;
      }
      if (offset === undefined) cursor += written;
    } else if (action === "close") {
      access.flush();
      access.close();
    } else if (action === "abort") {
      access?.close();
    }
    self.postMessage({ id });
  } catch (error) {
    self.postMessage({ id, error: error.message });
  }
};
