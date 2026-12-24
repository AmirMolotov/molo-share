package app.moloshare

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.SystemClock
import android.system.ErrnoException
import android.widget.Toast
import java.time.Instant

internal class RemoteDiagnostics(context: Context, recreated: Boolean) {
    private val storage = context.getSharedPreferences(STORE, Context.MODE_PRIVATE)
    private val start = SystemClock.elapsedRealtime()
    private val version = context.packageManager.getPackageInfo(context.packageName, 0).versionName
    private val previous = if (recreated) storage.getString(REPORT, null)?.takeLast(16_384) else null
    private val header = "Molo Share $version · Remote Control (Android)\n" +
        "${Build.MANUFACTURER} ${Build.MODEL} · Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})\n" +
        "Started ${Instant.now()}\n"
    private val entries = ArrayDeque<String>()

    @Synchronized
    fun record(event: String, failure: Throwable? = null) {
        if (entries.size == 36) entries.removeAt(1)
        val line = buildString {
            append("+${SystemClock.elapsedRealtime() - start} ms · $event")
            // Exception messages can contain addresses or raw protocol data.
            generateSequence(failure) { it.cause }.take(4).forEach { cause ->
                append("\n  ${cause.javaClass.name}")
                if (cause is ErrnoException) append(" (errno ${cause.errno})")
                cause.stackTrace.take(5).forEach { frame ->
                    append("\n    ${frame.className}.${frame.methodName}:${frame.lineNumber}")
                }
            }
        }
        entries.addLast(line)
        val report = header + entries.joinToString("\n")
        storage.edit().putString(REPORT, if (previous == null) report else "$report\n\nBefore recreation\n$previous").apply()
    }

    companion object {
        private const val STORE = "remote_diagnostics"
        private const val REPORT = "last_attempt"

        fun copyLast(context: Context) {
            val report = context.getSharedPreferences(STORE, Context.MODE_PRIVATE).getString(REPORT, null)
            if (report == null) {
                Toast.makeText(context, "Try Remote Control to create a diagnostic report.", Toast.LENGTH_SHORT).show()
                return
            }
            val clipboard = context.getSystemService(ClipboardManager::class.java) ?: return
            clipboard.setPrimaryClip(ClipData.newPlainText("Molo Share Remote Control diagnostics", report))
            if (Build.VERSION.SDK_INT < 33) {
                Toast.makeText(context, "Remote Control diagnostics copied", Toast.LENGTH_SHORT).show()
            }
        }
    }
}
