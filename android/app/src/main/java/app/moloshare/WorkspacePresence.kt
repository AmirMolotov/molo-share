package app.moloshare

import android.content.Context
import android.net.Uri
import android.os.SystemClock
import org.json.JSONArray
import org.json.JSONObject

internal class WorkspacePresence(private val context: Context) {
    private var connection: WorkspaceConnection? = null
    private var joinedAddress: Uri? = null
    private var nextCheck = 0L
    private var seenFiles = emptySet<String>()

    fun watch(base: String, device: Map<String, String>, publish: (JSONObject) -> Unit) {
        val address = Uri.parse(base)
        val current = connection?.takeIf { joinedAddress == address } ?: WorkspaceConnection(context, address, device).also {
            connection = it
            joinedAddress = address
            seenFiles = emptySet()
            nextCheck = 0L
        }
        val now = SystemClock.elapsedRealtime()
        if (now < nextCheck) return
        try {
            val snapshot = current.snapshot()
            val files = snapshot.getJSONArray("files").objects()
            val me = snapshot.getString("me")
            val newest = files.firstOrNull {
                it.isNull("recipient") && it.getString("id") !in seenFiles && it.optString("sender_id") != me
            }
            val direct = snapshot.incomingDirectFiles()
            val directNotice = direct.firstOrNull { it.id !in seenFiles }
            seenFiles = files.map { it.getString("id") }.toSet()
            val shared = files.filter { it.isNull("recipient") }
            val recent = JSONArray(shared.take(3).map { it.getString("name") })
            val event = JSONObject().put("base", base).put("shared", recent)
            newest?.let { event.put("notice", it.getString("sender") + " shared " + it.getString("name")) }
            directNotice?.let { event.put("directId", it.id).put("directMessage", it.message) }
            publish(event)
            DirectFileNotifications.post(context, address, device, direct)
        } catch (_: Exception) {
            // Older hosts have no workspace, and live hosts will be checked again.
            nextCheck = now + 30_000L
        }
    }
}
