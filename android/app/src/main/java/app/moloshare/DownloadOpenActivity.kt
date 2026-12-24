package app.moloshare

import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.webkit.MimeTypeMap
import java.io.FileNotFoundException

/** Notification taps enter a visible activity before handing off documents. */
class DownloadOpenActivity : Activity() {
    private var opened = false
    private var awaitingInstallerSettings = false
    private var resumeApkChooser = false
    private val fileName get() = intent.getStringExtra("name") ?: "Downloaded file"

    override fun onCreate(savedInstanceState: Bundle?) {
        setTheme(Appearance.theme(this))
        super.onCreate(savedInstanceState)
        awaitingInstallerSettings = savedInstanceState?.getBoolean("installerSettings") == true
        resumeApkChooser = savedInstanceState?.getBoolean("resumeChooser") == true
        opened = awaitingInstallerSettings
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBoolean("installerSettings", awaitingInstallerSettings)
        outState.putBoolean("resumeChooser", resumeApkChooser)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) openWhenFocused()
    }

    private fun openWhenFocused() {
        if (opened || isFinishing) return
        opened = true
        val uri = intent.data
        val name = fileName
        if (uri?.scheme != "content") {
            showError(name, "This download is unavailable.")
            return
        }
        if (resumeApkChooser) {
            resumeApkChooser = false
            openApkChooser(uri, name)
            return
        }
        openFile(uri, name)
    }

    private fun openFile(uri: Uri, name: String) {
        try {
            val type = fileMimeType(this, uri, name)
            if (type == APK_MIME) {
                showApkOptions(uri, name)
                return
            }
            val video = type.startsWith("video/") || name.substringAfterLast('.', "").lowercase() in
                setOf("mp4", "mkv", "webm", "mov", "m4v", "3gp")
            val destination = if (video || type.startsWith("image/") || imageName(name)) {
                Intent(this, PlayerActivity::class.java)
                    .setData(uri)
                    .putExtra("name", name)
                    .putExtra("image", !video)
            } else {
                systemFileIntent(uri, name, type)
            }
            startActivity(destination)
            finish()
        } catch (_: ActivityNotFoundException) {
            showError(name, "There’s no app installed that can open this file.")
        } catch (_: SecurityException) {
            showError(name, "Molo Share can no longer read this file. Open it from your Files app or download it again.")
        } catch (_: FileNotFoundException) {
            showError(name, "This file may have been moved or deleted.")
        }
    }

    private fun showApkOptions(uri: Uri, name: String) {
        val allowed = packageManager.canRequestPackageInstalls()
        val dialog = AlertDialog.Builder(this)
            .setTitle(name)
            .setNegativeButton("Cancel") { _, _ -> finish() }
            .setOnCancelListener { finish() }
        if (allowed) {
            dialog.setMessage("Choose an app to open this APK. Android will ask before installing it.")
                .setPositiveButton("Open with…") { _, _ -> openApkChooser(uri, name) }
        } else {
            dialog.setMessage("To open this APK with the package installer, allow installs from Molo Share in Android settings.")
                .setPositiveButton("Android settings") { _, _ -> requestInstallerAccess(uri, name) }
                .setNeutralButton("Open with…") { _, _ -> openApkChooser(uri, name) }
        }
        dialog.show()
    }

    private fun requestInstallerAccess(uri: Uri, name: String) {
        val settings = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.fromParts("package", packageName, null))
        try {
            awaitingInstallerSettings = true
            startActivityForResult(settings, INSTALLER_SETTINGS)
        } catch (_: ActivityNotFoundException) {
            awaitingInstallerSettings = false
            openApkChooser(uri, name)
        } catch (_: SecurityException) {
            awaitingInstallerSettings = false
            showError(name, "Android blocked access to installation settings on this device.")
        }
    }

    @Deprecated("Receives the return from Android installer settings")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != INSTALLER_SETTINGS) return
        awaitingInstallerSettings = false
        resumeApkChooser = packageManager.canRequestPackageInstalls()
        opened = false
        if (hasWindowFocus()) openWhenFocused()
    }

    private fun openApkChooser(uri: Uri, name: String) {
        try {
            startActivity(Intent.createChooser(systemFileIntent(uri, name, APK_MIME), "Open APK with"))
            finish()
        } catch (_: ActivityNotFoundException) {
            showError(name, "Android couldn’t find an app to open this APK.")
        } catch (_: SecurityException) {
            showError(name, "Android couldn’t give the installer access to this file. Download it again and try opening it.")
        }
    }

    private fun showError(name: String, message: String) {
        AlertDialog.Builder(this).setTitle(name).setMessage(message)
            .setPositiveButton("Close") { _, _ -> finish() }
            .setOnCancelListener { finish() }
            .show()
    }

    private companion object {
        const val INSTALLER_SETTINGS = 300
    }
}

private const val APK_MIME = "application/vnd.android.package-archive"

internal fun fileMimeType(context: Context, uri: Uri, name: String): String {
    val extension = name.substringAfterLast('.', "").lowercase()
    if (extension == "apk") return APK_MIME
    return MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
        ?: context.contentResolver.getType(uri) ?: "application/octet-stream"
}

internal fun systemFileIntent(uri: Uri, name: String, type: String): Intent =
    Intent(Intent.ACTION_VIEW).setDataAndType(uri, type)
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        .apply { clipData = ClipData.newRawUri(name, uri) }
