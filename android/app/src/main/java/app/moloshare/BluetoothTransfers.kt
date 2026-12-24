package app.moloshare

import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothServerSocket
import android.bluetooth.BluetoothSocket
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.InputStream
import java.nio.file.FileAlreadyExistsException
import java.nio.file.Files
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

internal class BluetoothTransfers {
    private val worker = Executors.newFixedThreadPool(2)
    private val sending = AtomicBoolean()
    private var waiting: ReceiveSession? = null
    @Volatile private var outgoing: BluetoothSocket? = null
    @Volatile private var closed = false

    @Synchronized
    fun listen(
        adapter: BluetoothAdapter,
        inbox: File,
        onWaiting: () -> Unit,
        onProgress: (String, Long) -> Unit,
        onDone: (Result<File>) -> Unit,
    ): Boolean {
        if (waiting != null) return false
        val session = ReceiveSession()
        waiting = session
        worker.execute {
            val result = runCatching {
                adapter.listenUsingRfcommWithServiceRecord("Molo Share", SERVICE).use { listener ->
                    session.listen(listener)
                    onWaiting()
                    listener.accept(TIMEOUT_MS).use { socket ->
                        session.connect(socket)
                        check(socket.remoteDevice.bondState == BluetoothDevice.BOND_BONDED) {
                            "Pair the sending phone in Android Bluetooth settings first."
                        }
                        receive(socket, inbox, onProgress)
                    }
                }
            }
            synchronized(this) { if (waiting === session) waiting = null }
            if (!session.cancelled) onDone(result)
        }
        return true
    }

    @Synchronized
    fun cancelReceive() {
        waiting?.cancel()
        waiting = null
    }

    fun send(device: BluetoothDevice, name: String, source: () -> InputStream, onDone: (Result<Unit>) -> Unit): Boolean {
        if (!sending.compareAndSet(false, true)) return false
        worker.execute {
            val result = runCatching {
                device.createRfcommSocketToServiceRecord(SERVICE).use { socket ->
                    outgoing = socket
                    check(!closed)
                    socket.connect()
                    val out = DataOutputStream(socket.outputStream.buffered())
                    out.writeUTF(PROTOCOL)
                    out.writeUTF(name)
                    source().use { input ->
                        val buffer = ByteArray(CHUNK)
                        while (true) {
                            val bytes = input.read(buffer)
                            if (bytes < 0) break
                            if (bytes == 0) continue
                            out.writeInt(bytes)
                            out.write(buffer, 0, bytes)
                        }
                    }
                    out.writeInt(0)
                    out.flush()
                    check(socket.inputStream.read() == 1) { "The phone did not confirm the transfer." }
                }
            }
            outgoing = null
            sending.set(false)
            if (!closed) onDone(result)
        }
        return true
    }

    fun close() {
        closed = true
        cancelReceive()
        runCatching { outgoing?.close() }
        worker.shutdownNow()
    }

    private fun receive(socket: BluetoothSocket, inbox: File, onProgress: (String, Long) -> Unit): File {
        val input = DataInputStream(socket.inputStream.buffered())
        check(input.readUTF() == PROTOCOL) { "The phone is using an unsupported transfer format." }
        val name = safeFileName(input.readUTF())
        // Keep incomplete files outside the visible inbox.
        val temporary = File.createTempFile("molo-bt-", ".part", inbox.parentFile)
        try {
            temporary.outputStream().buffered().use { out ->
                val buffer = ByteArray(CHUNK)
                var received = 0L
                onProgress(name, received)
                while (true) {
                    val bytes = input.readInt()
                    if (bytes == 0) break
                    check(bytes in 1..CHUNK) { "The phone sent an invalid file chunk." }
                    input.readFully(buffer, 0, bytes)
                    out.write(buffer, 0, bytes)
                    received += bytes
                    onProgress(name, received)
                }
            }
            val file = try {
                Files.move(temporary.toPath(), inbox.resolve(name).toPath()).toFile()
            } catch (_: FileAlreadyExistsException) {
                Files.move(temporary.toPath(), inbox.resolve("${UUID.randomUUID().toString().take(8)}-$name").toPath()).toFile()
            }
            socket.outputStream.write(1)
            socket.outputStream.flush()
            return file
        } finally {
            temporary.delete()
        }
    }

    private class ReceiveSession {
        @Volatile var cancelled = false
            private set
        private var listener: BluetoothServerSocket? = null
        private var socket: BluetoothSocket? = null

        @Synchronized fun listen(value: BluetoothServerSocket) {
            check(!cancelled)
            listener = value
        }

        @Synchronized fun connect(value: BluetoothSocket) {
            check(!cancelled)
            socket = value
        }

        @Synchronized fun cancel() {
            cancelled = true
            runCatching { listener?.close() }
            runCatching { socket?.close() }
        }
    }

    private companion object {
        val SERVICE: UUID = UUID.fromString("7668d6a0-ee66-4ebb-a202-b49eb2f60ade")
        const val PROTOCOL = "MOLOBT1"
        const val CHUNK = 64 * 1024
        const val TIMEOUT_MS = 120_000
    }
}

internal fun safeFileName(value: String): String {
    val name = value.substringAfterLast('/').substringAfterLast('\\')
        .filterNot { it.isISOControl() || it == ':' }.trim()
    if (name.isBlank() || name == "." || name == "..") return "received-file"
    if (name.toByteArray(Charsets.UTF_8).size <= 220) return name
    val ext = name.substringAfterLast('.', "").takeIf { it.length in 1..12 && it != name }
    val stem = if (ext == null) name else name.substringBeforeLast('.')
    val limited = stem.codePoints().limit(48).toArray()
    return String(limited, 0, limited.size) + if (ext == null) "" else ".$ext"
}
