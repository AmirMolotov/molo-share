package app.moloshare

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection

internal class WorkspaceConnection(
    private val context: Context,
    address: Uri,
    private val device: Map<String, String>,
) {
    val base: Uri = address.buildUpon().clearQuery().fragment(null).build()
    private val owner = address.encodedFragment
        ?.split('&')?.firstOrNull { it.startsWith("owner=") }?.substringAfter('=')
    private val settings = context.getSharedPreferences("workspace_membership", Context.MODE_PRIVATE)
    private val library = base.toString() + "library"
    private var key: String? = if (owner == null) settings.getString(base.toString(), null) else null

    fun snapshot(): JSONObject = try {
        request("state")
    } catch (error: ShareStatusException) {
        if (error.status != 401) throw error
        key = null
        request("state")
    }

    fun graph() = exchange("graph", "GET", null, emptyMap())
    fun link(address: String) = request("relays", "POST", JSONObject().put("link", address))
    fun unlink(id: String) = request("relays/$id", "DELETE")

    fun send(source: Uri, recipient: String?, route: String?) {
        val displayName = context.contentResolver.query(source, arrayOf(OpenableColumns.DISPLAY_NAME),
            null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
        val name = workspaceFileName(displayName.orEmpty())
        val query = Uri.Builder().appendQueryParameter("name", name)
        if (recipient != null) query.appendQueryParameter("recipient", recipient)
        if (!route.isNullOrEmpty()) query.appendQueryParameter("via", route)
        context.usePartyHttp(endpoint("files?${query.build().encodedQuery}"), library, credentials(), prepare = {
            it.requestMethod = "POST"
            it.doOutput = true
            it.setRequestProperty("Content-Type", "application/octet-stream")
            it.readTimeout = 60_000
            // Some document providers report an estimate or a stale size.
            it.setChunkedStreamingMode(64 * 1024)
        }) { connection ->
            val input = context.contentResolver.openInputStream(source) ?: throw IOException("Could not read the file.")
            input.use { from ->
                val output = connection.outputStream
                try {
                    from.copyTo(output)
                } catch (error: IOException) {
                    connection.disconnect()
                    throw error
                }
                output.close()
            }
            connection.checkWorkspaceStatus()
        }
    }

    fun save(id: String, destination: Uri) {
        val ticket = request("files/$id/ticket", "POST").getString("ticket")
        context.usePartyHttp(endpoint("save/$ticket"), library, emptyMap()) { connection ->
            connection.checkStatus()
            val output = context.contentResolver.openOutputStream(destination, "wt")
                ?: throw IOException("Could not write to the selected location.")
            output.use { to -> connection.inputStream.use { it.copyTo(to) } }
        }
    }

    private fun endpoint(path: String) = base.toString() + "workspace/" + path

    private fun credentials(): Map<String, String> {
        val member = key ?: synchronized(joinLock) {
            val saved = if (owner == null) settings.getString(base.toString(), null) else null
            val headers = when {
                owner != null -> device + ("X-Molo-Owner" to owner)
                saved != null -> device + ("X-Molo-Member" to saved)
                else -> device
            }
            val name = device.getValue("X-Molo-Device-Name")
            exchange("join", "POST", JSONObject().put("name", name), headers).getString("key").also {
                key = it
                if (owner == null) settings.edit().putString(base.toString(), it).apply()
            }
        }
        val headers = mapOf("X-Molo-Member" to member)
        return if (owner == null) headers else headers + ("X-Molo-Owner" to owner)
    }

    private fun request(path: String, method: String = "GET", data: JSONObject? = null): JSONObject =
        exchange(path, method, data, credentials())

    private fun exchange(path: String, method: String, data: JSONObject?, headers: Map<String, String>): JSONObject {
        val prepare: (HttpURLConnection) -> Unit = { connection ->
            connection.requestMethod = method
            connection.readTimeout = if (path == "graph") 15_000 else 5_000
            if (data != null) connection.writeJson(data)
        }
        val read: (HttpURLConnection) -> JSONObject = { connection ->
            connection.checkWorkspaceStatus()
            if (path == "relays" || method == "DELETE") JSONObject()
            else {
                connection.inputStream.use { JSONObject(it.readBounded(2 * 1024 * 1024)) }
            }
        }
        return if (method == "GET") {
            context.useHttp(endpoint(path), retryReadConnection = true, headers = headers, prepare = prepare, action = read)
        } else {
            context.usePartyHttp(endpoint(path), library, headers, prepare = prepare, action = read)
        }
    }

    private companion object {
        val joinLock = Any()
    }
}

private fun HttpURLConnection.writeJson(data: JSONObject) {
    val bytes = data.toString().toByteArray(Charsets.UTF_8)
    doOutput = true
    setRequestProperty("Content-Type", "application/json")
    setFixedLengthStreamingMode(bytes.size)
    outputStream.use { it.write(bytes) }
}

private fun HttpURLConnection.checkWorkspaceStatus() {
    val status = responseCode
    if (status in 200..299) return
    val message = runCatching { errorStream?.use { it.readBounded(512) } }.getOrNull()
    throw ShareStatusException(status, message?.takeIf { it.isNotBlank() } ?: "Workspace returned HTTP $status.")
}

internal fun JSONArray.objects(): List<JSONObject> = List(length(), ::getJSONObject)

private fun workspaceFileName(displayName: String): String {
    val cleaned = displayName.map {
        if (it.isISOControl() || it in "<>:\"/\\|?*") '_' else it
    }.joinToString("").trim().trimEnd('.', ' ').ifEmpty { "received-file" }
    val stem = cleaned.substringBefore('.').trimEnd().uppercase(java.util.Locale.ROOT)
    val reserved = stem in setOf("CON", "NUL", "AUX", "PRN", "CONIN$", "CONOUT$") ||
        (stem.startsWith("COM") || stem.startsWith("LPT")) &&
        stem.getOrNull(3)?.let { it in "0123456789¹²³" } == true
    val safe = if (reserved) "_$cleaned" else cleaned
    if (safe.toByteArray(Charsets.UTF_8).size <= 200) return safe
    val extension = safe.substringAfterLast('.', "").takeIf {
        it.isNotEmpty() && it.toByteArray(Charsets.UTF_8).size <= 24
    }
    val suffix = extension?.let { ".$it" }.orEmpty()
    val base = if (extension == null) safe else safe.substringBeforeLast('.')
    val codePoints = base.codePoints().limit(42).toArray()
    return String(codePoints, 0, codePoints.size).trimEnd('.', ' ').ifEmpty { "received-file" } + suffix
}
