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
import org.json.JSONObject

internal data class DirectFile(val id: String, val name: String, val sender: String) {
    val message get() = "$sender sent you $name"
}

internal fun JSONObject.incomingDirectFiles(): List<DirectFile> {
    val me = getString("me")
    return getJSONArray("files").objects()
        .filter { it.optString("recipient") == me && it.optString("sender_id") != me }
        .map { DirectFile(it.getString("id"), it.getString("name"), it.getString("sender")) }
}

internal object DirectFileNotifications {
    private const val CHANNEL = "direct-files"

    @Synchronized
    fun post(context: Context, address: Uri, device: Map<String, String>, files: List<DirectFile>) {
        if (files.isEmpty() || Build.VERSION.SDK_INT >= 33 &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        val manager = context.getSystemService(NotificationManager::class.java)
        if (!manager.areNotificationsEnabled()) return
        val settings = context.getSharedPreferences(CHANNEL, Context.MODE_PRIVATE)
        val notified = settings.getString("recent", "").orEmpty().split(',').filter(String::isNotEmpty).toMutableSet()
        val fresh = files.filter { it.id !in notified }
        if (fresh.isEmpty()) return
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Direct files", NotificationManager.IMPORTANCE_DEFAULT))
        for (file in fresh.asReversed()) {
            val intent = Intent(context, WorkspaceActivity::class.java).setData(address)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                .putExtra("deviceId", device.getValue("X-Molo-Device"))
                .putExtra("deviceName", device.getValue("X-Molo-Device-Name"))
                .putExtra("directFile", file.id)
            val pending = PendingIntent.getActivity(context, file.id.hashCode(), intent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            manager.notify(CHANNEL, file.id.hashCode(), Notification.Builder(context, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_download_done)
                .setContentTitle("Direct file received")
                .setContentText(file.message)
                .setStyle(Notification.BigTextStyle().bigText(file.message))
                .setContentIntent(pending)
                .addAction(Notification.Action.Builder(null, "View file", pending).build())
                .setAutoCancel(true)
                .build())
            notified.add(file.id)
        }
        settings.edit().putString("recent", notified.toList().takeLast(512).joinToString(",")).apply()
    }
}
