package app.moloshare

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.net.URL
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLHandshakeException
import javax.net.ssl.SSLSocket
import javax.net.ssl.TrustManager
import javax.net.ssl.X509TrustManager

internal data class RemotePairing(val host: String, val port: Int, val pin: ByteArray, val token: String) {
    companion object {
        private const val PREFIX = "MOLODESK:"

        fun parse(value: String): RemotePairing? {
            if (!value.startsWith(PREFIX) || value.length > 512) return null
            return runCatching {
                val data = JSONObject(value.removePrefix(PREFIX))
                val host = data.getString("host")
                val octets = host.split('.').map { it.toIntOrNull()?.takeIf { n -> n in 0..255 } }
                require(octets.size == 4 && octets.none { it == null })
                require(host == octets.joinToString("."))
                val first = octets[0]!!
                val second = octets[1]!!
                require(first == 10 || first == 172 && second in 16..31 || first == 192 && second == 168 ||
                    first == 169 && second == 254)
                val port = data.getInt("port")
                require(port == 48733)
                val pin = data.getString("pin")
                val token = data.getString("token")
                require(pin.matches(Regex("[a-f0-9]{64}")) && token.matches(Regex("[a-f0-9]{48}")))
                RemotePairing(host, port, pin.chunked(2).map { it.toInt(16).toByte() }.toByteArray(), token)
            }.getOrNull()
        }
    }
}

internal data class RemoteDisplay(val id: String, val name: String, val width: Int, val height: Int, val primary: Boolean)
internal data class RemoteFrame(
    val displays: List<RemoteDisplay>,
    val selected: String,
    val image: Bitmap?,
    val inputUnavailable: Boolean,
    val frameModes: Boolean,
)

internal enum class RemoteQuality(val title: String, val wire: String, val interval: Long) {
    FAST("Fast · up to 1280 px", "fast", 17),
    BALANCED("Balanced · up to 1920 px", "balanced", 17),
    SHARP("Sharp · up to 2560 px", "sharp", 55),
}

internal fun remoteSocket(bind: ((Socket) -> Unit)?, diagnostics: RemoteDiagnostics): Socket {
    if (bind != null) {
        val candidate = Socket()
        try {
            bind(candidate)
            diagnostics.record("Using a direct local network route")
            return candidate
        } catch (failure: Exception) {
            runCatching { candidate.close() }
            if (failure !is IOException && failure !is SecurityException) throw failure
            diagnostics.record("Android refused the preferred network bind; trying the default route", failure)
        }
    }
    diagnostics.record("Using Android's default network")
    return Socket()
}

internal class RemoteConnection(
    private val context: Context,
    private val pairing: RemotePairing,
    private val diagnostics: RemoteDiagnostics,
    private val frame: (RemoteFrame) -> Unit,
    private val reconnecting: () -> Unit,
    private val disconnected: (String) -> Unit,
) : AutoCloseable {
    private val closed = AtomicBoolean()
    private val lock = Object()
    private var screen: String? = null
    private var shown: String? = null
    private var quality = RemoteQuality.BALANCED
    private val queue = ArrayDeque<JSONObject>()
    @Volatile private var socket: Socket? = null
    private var phase = "opening socket"
    private var framesReceived = 0L

    fun start() {
        Thread(::run, "molo-remote-client").start()
    }

    fun select(id: String) = synchronized(lock) {
        screen = id
        shown = null
        queue.clear()
        lock.notifyAll()
    }

    fun setQuality(value: RemoteQuality) = synchronized(lock) {
        quality = value
        lock.notifyAll()
    }

    fun shown(id: String) = synchronized(lock) {
        if (screen == null) screen = id
        if (id == screen) shown = id
    }

    fun hidden() = synchronized(lock) {
        shown = null
        queue.clear()
    }

    fun send(input: JSONObject) = synchronized(lock) {
        if (closed.get() || shown == null || shown != screen) return@synchronized
        if (input.optString("type") == "move" && queue.lastOrNull()?.optString("type") == "move") {
            queue.removeLast()
        }
        queue.addLast(input)
        lock.notifyAll()
    }

    private data class Selection(val screen: String?, val quality: RemoteQuality)
    private data class Poll(val selection: Selection, val capture: Boolean, val json: JSONObject)

    // Owned by one TLS connection. Both threads access these fields under lock.
    private class Window {
        var outstanding = 0
        var stopped = false
        var idle = 0
    }

    private fun request(window: Window, frameModes: Boolean, lastCapture: Long, lastSelection: Selection?): Poll? = synchronized(lock) {
        while (!closed.get() && !window.stopped) {
            if (window.outstanding >= (if (frameModes) 2 else 1)) {
                lock.wait()
                continue
            }
            val selection = Selection(screen, quality)
            if (queue.isNotEmpty()) window.idle = 0
            val interval = when {
                !frameModes -> 83L
                window.idle >= 12 -> maxOf(quality.interval, 50L)
                else -> quality.interval
            }
            val remaining = interval - (SystemClock.uptimeMillis() - lastCapture)
            val capture = remaining <= 0 || lastSelection != selection
            if (capture || frameModes && queue.isNotEmpty()) {
                window.outstanding++
                return@synchronized Poll(selection, capture, requestData(selection, frameModes, capture))
            }
            lock.wait(remaining)
        }
        null
    }

    private fun requestData(selection: Selection, frameModes: Boolean, capture: Boolean): JSONObject {
        val inputs = JSONArray()
        var size = 0
        while (inputs.length() < 48 && queue.isNotEmpty()) {
            size += queue.first().toString().toByteArray(Charsets.UTF_8).size + 1
            if (size > 60_000) break
            inputs.put(queue.removeFirst())
        }
        return JSONObject().put("screen", selection.screen ?: JSONObject.NULL).put("input", inputs).apply {
            if (frameModes) put("quality", selection.quality.wire).put("input_only", !capture)
        }
    }

    private fun run() {
        var resumeToken: String? = null
        var retryUntil = 0L
        while (!closed.get()) {
            val error = try {
                exchange(resumeToken ?: pairing.token, resumeToken != null) { ready, firstFrame ->
                    if (ready != null) resumeToken = ready
                    if (firstFrame) retryUntil = 0
                }
                return
            } catch (error: Exception) {
                error
            } finally {
                runCatching { socket?.close() }
                socket = null
            }
            if (closed.get()) return
            diagnostics.record("Connection failed while $phase (frames received: $framesReceived)", error)
            val badCertificate = error is SSLHandshakeException || error.cause is CertificateException
            if (resumeToken != null && error is IOException && !badCertificate && error !is InvalidFrame) {
                val now = SystemClock.elapsedRealtime()
                if (retryUntil == 0L) {
                    retryUntil = now + 16_000
                    diagnostics.record("Attempting to resume the session")
                    hidden()
                    reconnecting()
                }
                if (now < retryUntil) {
                    SystemClock.sleep(450)
                    continue
                }
            }
            val reason = when {
                badCertificate ->
                    "The PC could not be verified. Scan a new QR on Windows."
                error is InvalidFrame -> "The PC sent an unreadable display stream. Try updating Molo Share on Windows."
                resumeToken != null -> "The connection to Windows was lost. Scan a new QR to reconnect."
                error is java.net.ConnectException || error is SocketTimeoutException ->
                    "Could not reach the PC. Check Wi-Fi and Remote Control on Windows."
                else -> "Remote Control ended. To reconnect, scan a new QR on Windows."
            }
            diagnostics.record("Session ended")
            disconnected(reason)
            return
        }
    }

    private fun exchange(token: String, resuming: Boolean, progress: (String?, Boolean) -> Unit) {
        phase = "choosing a local network"
        val address = InetSocketAddress(pairing.host, pairing.port)
        val network = routeToPeer(context, URL("https", pairing.host, pairing.port, "/"))
        phase = "binding the preferred network"
        val plain = remoteSocket(network?.let { preferred -> { candidate -> preferred.bindSocket(candidate) } }, diagnostics)
        phase = "opening the TCP connection"
        socket = plain
        if (closed.get()) return
        plain.tcpNoDelay = true
        plain.soTimeout = if (resuming) 2_500 else 6_000
        plain.connect(address, if (resuming) 1_800 else 4_000)
        phase = "negotiating TLS"
        val tls = sslContext().socketFactory.createSocket(plain, pairing.host, pairing.port, true) as SSLSocket
        tls.use {
            tls.enabledProtocols = tls.supportedProtocols.filter { it == "TLSv1.3" || it == "TLSv1.2" }.toTypedArray()
            tls.startHandshake()
            diagnostics.record("TLS connected (${tls.session.protocol})")
            phase = "waiting for pairing acknowledgement"
            val input = DataInputStream(BufferedInputStream(tls.inputStream))
            val output = DataOutputStream(BufferedOutputStream(tls.outputStream))
            output.message(JSONObject().put("version", 1).put("token", token).put("device", Build.MODEL.take(64)))
            val hello = input.message()
            if (!hello.optBoolean("ok")) throw IOException("Pairing was rejected.")
            val resume = hello.optString("resume").takeIf { it.matches(Regex("[a-f0-9]{48}")) }
            diagnostics.record(if (resuming) "Windows accepted the resumed session" else "Windows accepted pairing")
            progress(resume, false)
            tls.soTimeout = 12_000
            var firstFrame = true
            val frameModes = hello.optBoolean("frameModes")
            val window = Window()
            // Keep input writable during JPEG transfer and decoding, with bounded backpressure.
            val sender = Thread({
                try {
                    var lastCapture = 0L
                    var lastSelection: Selection? = null
                    while (true) {
                        val poll = request(window, frameModes, lastCapture, lastSelection) ?: break
                        if (poll.capture) {
                            lastCapture = SystemClock.uptimeMillis()
                            lastSelection = poll.selection
                        }
                        output.message(poll.json)
                    }
                    if (closed.get()) output.message(JSONObject().put("close", true))
                } catch (error: Exception) {
                    if (!closed.get()) diagnostics.record("Display request failed", error)
                    runCatching { plain.close() }
                }
            }, "molo-remote-sender")
            sender.start()
            try {
                while (!closed.get()) {
                    phase = "reading display metadata"
                    val next = input.displayFrame(frameModes)
                    synchronized(lock) {
                        window.outstanding--
                        window.idle = if (next == null) minOf(12, window.idle + 1) else 0
                        lock.notifyAll()
                    }
                    if (next == null) continue
                    framesReceived++
                    if (firstFrame) {
                        diagnostics.record("First display response (${next.displays.size} displays, image decoded: ${next.image != null})")
                        progress(null, true)
                        firstFrame = false
                    }
                    phase = "queuing the display frame"
                    frame(next)
                }
            } finally {
                synchronized(lock) {
                    window.stopped = true
                    lock.notifyAll()
                }
                if (!closed.get()) runCatching { plain.close() }
                sender.join()
            }
        }
    }

    private class InvalidFrame : IOException("Invalid display frame")

    private fun DataInputStream.displayFrame(frameModes: Boolean): RemoteFrame? {
        val response = message()
        val length = response.getInt("jpeg")
        if (length !in 0..4_194_304) throw InvalidFrame()
        if (frameModes && length == 0 && response.optBoolean("unchanged")) return null
        val entries = response.getJSONArray("monitors")
        val displays = List(entries.length()) { index ->
            val display = entries.getJSONObject(index)
            RemoteDisplay(display.getString("id"), display.getString("name"), display.getInt("width"),
                display.getInt("height"), display.optBoolean("primary"))
        }
        val bitmap = if (length == 0) null else ByteArray(length).let { bytes ->
            phase = "reading the JPEG ($length bytes)"
            readFully(bytes)
            phase = "decoding the JPEG ($length bytes)"
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
            if (bounds.outWidth in 1..2560 && bounds.outHeight in 1..2560) {
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
            } else null
        }
        return RemoteFrame(displays, response.getString("selected"), bitmap, response.optBoolean("inputUnavailable"), frameModes)
    }

    private fun sslContext(): SSLContext {
        // The QR pins the certificate obtained directly from the PC's screen.
        val trust = object : X509TrustManager {
            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
            override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) {
                throw CertificateException("Client certificates are not used")
            }
            override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
                val cert = chain.firstOrNull() ?: throw CertificateException("Missing remote certificate")
                val digest = MessageDigest.getInstance("SHA-256").digest(cert.encoded)
                if (!MessageDigest.isEqual(digest, pairing.pin)) throw CertificateException("Remote certificate changed")
            }
        }
        return SSLContext.getInstance("TLS").apply { init(null, arrayOf<TrustManager>(trust), null) }
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        hidden()
        synchronized(lock) { lock.notifyAll() }
        val pending = socket ?: return
        // Let the worker send a close request, then interrupt it if the network is stalled.
        Handler(Looper.getMainLooper()).postDelayed({ runCatching { pending.close() } }, 500)
    }

    private fun DataInputStream.message(): JSONObject {
        val size = readInt()
        if (size !in 1..65536) throw IOException("Invalid remote message.")
        return JSONObject(ByteArray(size).also { readFully(it) }.toString(Charsets.UTF_8))
    }

    private fun DataOutputStream.message(value: JSONObject) {
        val bytes = value.toString().toByteArray(Charsets.UTF_8)
        writeInt(bytes.size)
        write(bytes)
        flush()
    }
}
