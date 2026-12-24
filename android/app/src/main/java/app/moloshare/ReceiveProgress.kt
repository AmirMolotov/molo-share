package app.moloshare

import android.os.SystemClock
import org.json.JSONObject
import java.io.InputStream
import java.io.OutputStream

internal class ReceiveProgress(
    val id: String,
    private val name: String,
    private val publish: (String) -> Unit,
) {
    private val started = SystemClock.elapsedRealtime()
    private var lastUpdate = 0L

    fun report(received: Long, total: Long = -1, force: Boolean = false) {
        val now = SystemClock.elapsedRealtime()
        if (!force && now - lastUpdate < 220L) return
        lastUpdate = now
        publish(JSONObject().put("id", id).put("name", name).put("received", received)
            .put("total", if (total >= 0) total else JSONObject.NULL)
            .put("speed", (received.toDouble() * 1000 / (now - started).coerceAtLeast(1)).toLong())
            .put("complete", false).toString())
    }

    fun copy(input: InputStream, output: OutputStream, total: Long): Long {
        var received = 0L
        val buffer = ByteArray(64 * 1024)
        report(0, total, force = true)
        while (true) {
            val count = input.read(buffer)
            if (count < 0) break
            output.write(buffer, 0, count)
            received += count
            report(received, total)
        }
        return received
    }
}
