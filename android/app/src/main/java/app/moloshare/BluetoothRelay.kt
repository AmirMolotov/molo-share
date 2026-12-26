package app.moloshare

import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothSocket
import java.io.Closeable
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

internal class BluetoothRelay : Closeable {
    data class Route(val receiver: UUID, val name: String, val hops: List<String>)

    private val worker = Executors.newSingleThreadExecutor()
    private val deadlines = Executors.newSingleThreadScheduledExecutor()
    private var active: Session? = null

    // A receiving session advertises a fresh ID. A forwarding session only advertises
    // receivers that it can currently reach through another bonded phone.
    fun listen(
        adapter: BluetoothAdapter,
        inbox: File?,
        onReady: () -> Unit,
        onProgress: (String, Long) -> Unit,
        onDone: (Result<File?>) -> Unit,
    ) = start(onDone) { session ->
        val receiver = inbox?.let { UUID.randomUUID() }
        val name = if (receiver == null) "" else phoneName(adapter.name.orEmpty())
        session.use(adapter.listenUsingRfcommWithServiceRecord("Molo Share Relay", SERVICE)) { listener ->
            onReady()
            while (true) {
                val socket = listener.accept()
                val file = session.use(socket) {
                    try {
                        serve(adapter, session, socket, receiver, name, inbox, onProgress)
                    } catch (_: IOException) {
                        // A discovery request or an interrupted transfer must not stop listening.
                        if (!session.closed) onReady()
                        null
                    }
                }
                if (file != null) return@use file
            }
            @Suppress("UNREACHABLE_CODE")
            null
        }
    }

    fun find(adapter: BluetoothAdapter, onDone: (Result<List<Route>>) -> Unit) =
        start(onDone) { session ->
            findFrom(
                adapter, session, emptySet(), MAX_HOPS,
                System.nanoTime() + TimeUnit.SECONDS.toNanos(20), minHops = 2,
            )
                .sortedBy { it.name.lowercase() }
        }

    fun send(
        adapter: BluetoothAdapter,
        route: Route,
        name: String,
        source: () -> InputStream,
        onDone: (Result<Unit>) -> Unit,
    ) = start(onDone) { session ->
        sendTo(adapter, session, route, name) { out ->
            source().use { writeBluetoothChunks(it, out) }
        }
    }

    @Synchronized
    fun stop() {
        active?.close()
        active = null
    }

    override fun close() {
        stop()
        worker.shutdownNow()
        deadlines.shutdownNow()
    }

    @Synchronized
    private fun <T> start(onDone: (Result<T>) -> Unit, work: (Session) -> T): Boolean {
        if (active != null || worker.isShutdown) return false
        val session = Session()
        active = session
        worker.execute {
            val result = runCatching { work(session) }
            val report = synchronized(this) {
                if (active !== session) false else {
                    active = null
                    true
                }
            }
            session.close()
            if (report) onDone(result)
        }
        return true
    }

    private fun serve(
        adapter: BluetoothAdapter,
        session: Session,
        socket: BluetoothSocket,
        receiver: UUID?,
        name: String,
        inbox: File?,
        onProgress: (String, Long) -> Unit,
    ): File? {
        val upstream = socket.remoteDevice
        requirePacket(upstream.bondState == BluetoothDevice.BOND_BONDED)
        val input = DataInputStream(socket.inputStream.buffered())
        val out = DataOutputStream(socket.outputStream.buffered())
        val deadline = closeAfter(socket, 22_000)
        try {
            requirePacket(input.readUTF() == PROTOCOL)
            when (input.readUnsignedByte()) {
                FIND -> {
                    val remaining = input.readUnsignedByte()
                    requirePacket(remaining < MAX_HOPS)
                    val visited = input.readAddresses(MAX_HOPS * 2).toSet() + upstream.address
                    val budget = input.readInt().coerceIn(0, 20_000)
                    val routes = when {
                        receiver != null -> listOf(Route(receiver, name, emptyList()))
                        remaining == 0 -> emptyList()
                        else -> findFrom(
                            adapter, session, visited, remaining,
                            System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(budget.toLong()),
                        )
                    }
                    out.writeByte(routes.size)
                    for (route in routes) {
                        out.writeUTF(route.receiver.toString())
                        out.writeUTF(route.name)
                        out.writeAddresses(route.hops)
                    }
                    out.flush()
                }
                SEND -> {
                    val id = input.readId()
                    val hops = input.readAddresses(MAX_HOPS - 1)
                    requirePacket(upstream.address !in hops)
                    val fileName = safeFileName(input.readUTF())
                    if (inbox != null) {
                        requirePacket(receiver == id && hops.isEmpty())
                        deadline.cancel(false)
                        out.confirm()
                        val file = receiveBluetoothFile(input, inbox, fileName, onProgress)
                        try {
                            out.confirm()
                        } catch (_: IOException) {
                            // The file is already in the inbox even if the acknowledgement was lost.
                        }
                        return file
                    }
                    requirePacket(hops.isNotEmpty())
                    sendTo(adapter, session, Route(id, "", hops), fileName) { downstream ->
                        deadline.cancel(false)
                        out.confirm()
                        copyBluetoothChunks(input) { buffer, bytes ->
                            downstream.writeInt(bytes)
                            downstream.write(buffer, 0, bytes)
                        }
                        downstream.writeInt(0)
                    }
                    out.confirm()
                }
                else -> throw IOException("Unknown Bluetooth relay request.")
            }
            return null
        } finally {
            deadline.cancel(false)
        }
    }

    private fun findFrom(
        adapter: BluetoothAdapter,
        session: Session,
        visited: Set<String>,
        remaining: Int,
        deadline: Long,
        minHops: Int = 1,
    ): List<Route> {
        val found = linkedMapOf<UUID, Route>()
        val neighbors = adapter.bondedDevices.filter { it.address !in visited }
        for (device in neighbors) {
            val available = TimeUnit.NANOSECONDS.toMillis(deadline - System.nanoTime()).toInt()
            if (available < 100 || session.closed || found.size >= MAX_ROUTES) break
            val address = device.address
            val routes = try {
                connect(session, device, available.coerceAtMost(2_500)) { socket ->
                    val budget = TimeUnit.NANOSECONDS.toMillis(deadline - System.nanoTime()).toInt()
                    val timeout = closeAfter(socket, budget.coerceAtLeast(1))
                    try {
                        val out = DataOutputStream(socket.outputStream.buffered())
                        out.writeUTF(PROTOCOL)
                        out.writeByte(FIND)
                        out.writeByte(remaining - 1)
                        out.writeAddresses((visited + address).toList())
                        out.writeInt((budget - 100).coerceAtLeast(0))
                        out.flush()
                        val input = DataInputStream(socket.inputStream.buffered())
                        val count = input.readUnsignedByte()
                        requirePacket(count <= MAX_ROUTES)
                        List(count) {
                            val id = input.readId()
                            val name = phoneName(input.readUTF())
                            val tail = input.readAddresses(remaining - 1)
                            requirePacket(tail.none { it in visited || it == address })
                            Route(id, name, listOf(address) + tail)
                        }
                    } finally {
                        timeout.cancel(false)
                    }
                }
            } catch (_: IOException) {
                emptyList()
            }
            for (route in routes) {
                if (route.hops.size < minHops) continue
                val existing = found[route.receiver]
                if (existing == null && found.size >= MAX_ROUTES) continue
                if (existing == null || route.hops.size < existing.hops.size) found[route.receiver] = route
            }
        }
        return found.values.toList()
    }

    private fun sendTo(
        adapter: BluetoothAdapter,
        session: Session,
        route: Route,
        name: String,
        write: (DataOutputStream) -> Unit,
    ) {
        val device = adapter.bondedDevices.find { it.address == route.hops.first() }
            ?: throw IOException("A Bluetooth relay is no longer paired.")
        connect(session, device, 4_000) { socket ->
            val out = DataOutputStream(socket.outputStream.buffered())
            val input = DataInputStream(socket.inputStream.buffered())
            val timeout = closeAfter(socket, 20_000)
            try {
                out.writeUTF(PROTOCOL)
                out.writeByte(SEND)
                out.writeUTF(route.receiver.toString())
                out.writeAddresses(route.hops.drop(1))
                out.writeUTF(name)
                out.flush()
                if (input.read() != 1) throw IOException("The receiver is no longer available.")
            } finally {
                timeout.cancel(false)
            }
            write(out)
            out.flush()
            if (input.read() != 1) throw IOException("The receiver did not confirm delivery.")
        }
    }

    private fun <T> connect(session: Session, device: BluetoothDevice, timeout: Int, block: (BluetoothSocket) -> T): T =
        session.use(device.createRfcommSocketToServiceRecord(SERVICE)) { socket ->
            val deadline = closeAfter(socket, timeout)
            try {
                socket.connect()
            } finally {
                deadline.cancel(false)
            }
            block(socket)
        }

    private fun closeAfter(socket: BluetoothSocket, millis: Int) =
        deadlines.schedule({ runCatching { socket.close() } }, millis.toLong(), TimeUnit.MILLISECONDS)

    private class Session : Closeable {
        private val resources = mutableSetOf<Closeable>()
        @Volatile var closed = false
            private set

        fun <C : Closeable, T> use(resource: C, block: (C) -> T): T = resource.use {
            synchronized(this) {
                if (closed) throw IOException("Bluetooth relay stopped.")
                resources.add(it)
            }
            try {
                block(it)
            } finally {
                synchronized(this) { resources.remove(it) }
            }
        }

        override fun close() {
            val closing = synchronized(this) {
                closed = true
                resources.toList().also { resources.clear() }
            }
            closing.forEach { runCatching { it.close() } }
        }
    }

    private companion object {
        val SERVICE: UUID = UUID.fromString("6b3328e6-11ec-422d-85be-409cb5d29018")
        const val PROTOCOL = "MOLORELAY1"
        const val FIND = 1
        const val SEND = 2
        const val MAX_HOPS = 4
        const val MAX_ROUTES = 32

        fun requirePacket(valid: Boolean) {
            if (!valid) throw IOException("Invalid Bluetooth relay message.")
        }

        fun phoneName(value: String) = value.filterNot { it.isISOControl() }.trim().take(64).ifEmpty { "Android phone" }

        fun DataInputStream.readId(): UUID = try {
            UUID.fromString(readUTF())
        } catch (_: IllegalArgumentException) {
            throw IOException("Invalid Bluetooth receiver.")
        }

        fun DataInputStream.readAddresses(limit: Int): List<String> {
            val count = readUnsignedByte()
            requirePacket(count <= limit)
            val addresses = List(count) { readUTF() }
            requirePacket(addresses.all { BluetoothAdapter.checkBluetoothAddress(it) } && addresses.distinct().size == count)
            return addresses
        }

        fun DataOutputStream.writeAddresses(addresses: List<String>) {
            writeByte(addresses.size)
            addresses.forEach { writeUTF(it) }
        }

        fun DataOutputStream.confirm() {
            writeByte(1)
            flush()
        }
    }
}
