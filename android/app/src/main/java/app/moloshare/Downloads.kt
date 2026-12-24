package app.moloshare

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject

internal class Downloads(private val context: Context) {
    private val preferences = context.getSharedPreferences("molo-downloads", Context.MODE_PRIVATE)
    private val notifications = context.getSystemService(NotificationManager::class.java)
    private data class Completion(val id: String, val uri: Uri, val name: String, val title: String)
    private val pending = ArrayDeque<Completion>()
    private var awaitingPermission = false

    init {
        notifications.createNotificationChannel(
            NotificationChannel(CHANNEL, "Completed downloads", NotificationManager.IMPORTANCE_DEFAULT),
        )
        // Refresh outstanding download notifications after an app update without reposting dismissed ones.
        val saved = recent()
        val active = notifications.activeNotifications.associateBy { it.id }
        for (index in 0 until saved.length()) {
            val item = saved.optJSONObject(index) ?: continue
            val id = item.optString("id")
            val posted = active[id.hashCode()] ?: continue
            runCatching {
                val destination = pendingOpen(id, Uri.parse(item.getString("uri")), item.getString("name"))
                notifications.notify(posted.tag, posted.id, Notification.Builder.recoverBuilder(context, posted.notification)
                    .setContentIntent(destination)
                    .setOnlyAlertOnce(true)
                    .build())
            }
        }
    }

    @Synchronized
    fun recent(): JSONArray = JSONArray(preferences.getString("recent", "[]"))

    @Synchronized
    fun record(id: String, uri: Uri, name: String, bytes: Long): JSONArray {
        val saved = JSONObject().put("id", id).put("uri", uri.toString()).put("name", name).put("bytes", bytes)
        val previous = recent()
        val next = JSONArray().put(saved)
        for (index in 0 until previous.length()) {
            val item = previous.getJSONObject(index)
            if (item.optString("uri") != uri.toString() && next.length() < 24) next.put(item)
        }
        preferences.edit().putString("recent", next.toString()).apply()
        notify(id, uri, name, "Download complete")
        return next
    }

    @Synchronized
    fun awaitPermission() { awaitingPermission = true }

    @Synchronized
    fun permissionResult(granted: Boolean) {
        awaitingPermission = false
        val saved = pending.toList()
        pending.clear()
        if (granted) saved.forEach { notify(it.id, it.uri, it.name, it.title) }
    }

    @Synchronized
    fun notify(id: String, uri: Uri, name: String, title: String) {
        if (Build.VERSION.SDK_INT < 33 || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED) {
            runCatching {
                notifications.notify(id.hashCode(), Notification.Builder(context, CHANNEL)
                    .setSmallIcon(android.R.drawable.stat_sys_download_done)
                    .setContentTitle(title)
                    .setContentText(name)
                    .setContentIntent(pendingOpen(id, uri, name))
                    .setAutoCancel(true)
                    .build())
            }
        } else if (awaitingPermission) {
            if (pending.size == 12) pending.removeFirst()
            pending.addLast(Completion(id, uri, name, title))
        }
    }

    fun open(id: String) {
        val entries = recent()
        val item = (0 until entries.length()).map(entries::getJSONObject).first { it.getString("id") == id }
        context.startActivity(openIntent(Uri.parse(item.getString("uri")), item.getString("name")))
    }

    fun openIntent(uri: Uri, name: String): Intent =
        Intent(context, DownloadOpenActivity::class.java).setData(uri).putExtra("name", name)

    private fun pendingOpen(id: String, uri: Uri, name: String): PendingIntent = PendingIntent.getActivity(
        context, id.hashCode(), openIntent(uri, name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private companion object {
        const val CHANNEL = "downloads"
    }
}
