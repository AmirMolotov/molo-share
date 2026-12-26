package app.moloshare

import android.Manifest
import android.app.AlertDialog
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothManager
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.provider.Settings
import android.text.InputFilter
import android.text.InputType
import android.webkit.MimeTypeMap
import android.widget.EditText
import dev.rune.RuneActivity
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.DataInputStream
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.nio.file.FileAlreadyExistsException
import java.nio.file.Files
import java.util.UUID
import java.util.concurrent.Executors

class MainActivity : RuneActivity() {
    private external fun nativeAttach()
    private external fun nativeDetach()
    private external fun nativeEvent(kind: String, data: String)
    private external fun nativePeer(operation: String, data: String): String
    private external fun nativeThumbnail(key: String, width: Int, height: Int, rgba: ByteArray)

    private var saveUrl: String? = null
    private var saveSource: String? = null
    private var openAfterSave = false
    private var pendingSaveName: String? = null
    private var receivedFile: String? = null
    private var activePicker = false
    private var searchingShares = false
    private lateinit var downloads: Downloads
    private val watching = java.util.concurrent.atomic.AtomicBoolean()
    private val workspacePresence by lazy { WorkspacePresence(this) }
    private val sharingDevice by lazy {
        val settings = getSharedPreferences("sharing_device", MODE_PRIVATE)
        val id = settings.getString("id", null) ?: UUID.randomUUID().toString().also {
            settings.edit().putString("id", it).apply()
        }
        val name = Build.MODEL.filter { it in ' '..'~' }.trim().take(64).ifEmpty { "Android phone" }
        mapOf("X-Molo-Device" to id, "X-Molo-Device-Name" to name)
    }
    private var opticalFrameBytes = 480
    @Volatile private var wifiRoot: File? = null
    // Read and written by peerWorker.
    private var wifiAddress: String? = null
    private val hostNetworks = getHostNetworkCallback()
    @Volatile private var opticalSource: File? = null
    private var bluetoothPermissionAction: (() -> Unit)? = null
    private val bluetooth = BluetoothTransfers()
    private val bluetoothRelay = BluetoothRelay()
    private val peerWorker = Executors.newSingleThreadExecutor()
    private val thumbnails = Executors.newFixedThreadPool(2)
    private val inbox: File get() = filesDir.resolve("Peer inbox").apply { mkdirs() }

    override fun onCreate(savedInstanceState: Bundle?) {
        setTheme(Appearance.theme(this))
        super.onCreate(savedInstanceState)
        Appearance.applyBars(this)
        nativeAttach()
        nativeEvent("appearance", if (Appearance.dark(this)) "dark" else "light")
        downloads = Downloads(this)
        nativeEvent("downloads", downloads.recent().toString())
        saveUrl = savedInstanceState?.getString("saveUrl")
        saveSource = savedInstanceState?.getString("saveSource")
        openAfterSave = savedInstanceState?.getBoolean("openAfterSave") == true
        pendingSaveName = savedInstanceState?.getString("name")
        receivedFile = savedInstanceState?.getString("receivedFile")
        wifiRoot = savedInstanceState?.getString("wifiRoot")?.let(::File)?.takeIf(File::isDirectory)
        opticalSource = savedInstanceState?.getString("opticalSource")?.let(::File)
        activePicker = savedInstanceState?.getBoolean("picker") == true
        opticalFrameBytes = savedInstanceState?.getInt("opticalFrameBytes", opticalFrameBytes) ?: opticalFrameBytes
        getSystemService(ConnectivityManager::class.java)?.registerNetworkCallback(
            NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .addTransportType(NetworkCapabilities.TRANSPORT_ETHERNET)
                .build(),
            hostNetworks,
        )
        if (wifiRoot != null) peerWorker.execute { runPeer { refreshHostAddress(restored = true) } }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString("saveUrl", saveUrl)
        outState.putString("saveSource", saveSource)
        outState.putBoolean("openAfterSave", openAfterSave)
        outState.putString("name", pendingSaveName)
        outState.putString("receivedFile", receivedFile)
        outState.putString("wifiRoot", wifiRoot?.absolutePath)
        outState.putString("opticalSource", opticalSource?.absolutePath)
        outState.putBoolean("picker", activePicker)
        outState.putInt("opticalFrameBytes", opticalFrameBytes)
    }

    override fun onDestroy() {
        getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(hostNetworks)
        bluetoothRelay.close()
        bluetooth.close()
        if (isFinishing && !isChangingConfigurations) peerWorker.execute { stopWifi(); clearOptical() }
        peerWorker.shutdown()
        thumbnails.shutdownNow()
        nativeDetach()
        super.onDestroy()
    }

    // Called by Rune's Rust state. The Activity owns platform permissions and pickers.
    @Suppress("unused")
    fun dispatch(kind: String, data: String) {
        runOnUiThread {
            runCatching { handle(kind, JSONObject(data)) }.onFailure {
                activePicker = false
                nativeEvent("error", "Android could not open this action.")
            }
        }
    }

    private fun handle(kind: String, data: JSONObject) {
        when (kind) {
            "gallery_tick" -> window.decorView.performHapticFeedback(android.view.HapticFeedbackConstants.CLOCK_TICK)
            "appearance" -> {
                Appearance.set(this, data.getBoolean("dark"))
                setTheme(Appearance.theme(this))
                Appearance.applyBars(this)
            }
            "scan" -> if (!activePicker) {
                activePicker = true
                startActivityForResult(Intent(this, ScanActivity::class.java), SCAN)
            }
            "workspace" -> runCatching {
                val url = data.optString("url", "").ifBlank {
                    peerObject("workspace", peerInput()).getString("url")
                }
                startActivity(Intent(this, WorkspaceActivity::class.java).setData(Uri.parse(url))
                    .putExtra("deviceId", sharingDevice.getValue("X-Molo-Device"))
                    .putExtra("deviceName", sharingDevice.getValue("X-Molo-Device-Name"))
                    .putExtra("directFile", data.optString("directFile"))
                    .putExtra("pick", data.optBoolean("pick")))
            }.onFailure { nativeEvent("error", it.localizedMessage ?: "Could not open the workspace.") }
            "list" -> workers.execute {
                val response = JSONObject().put("id", data.getLong("id")).put("path", data.getString("path"))
                    .put("quiet", data.optBoolean("quiet"))
                runCatching {
                    useHttp(data.getString("url"), retryReadConnection = true) { connection ->
                        connection.checkStatus()
                        val payload = connection.inputStream.use { it.readBounded(8 * 1024 * 1024) }
                        response.put("files", JSONArray(payload))
                        response.put("revision", connection.getHeaderField("X-Molo-Revision")?.toLongOrNull())
                        response.put("stamp", connection.getHeaderField("X-Molo-Folder-Stamp"))
                    }
                }.onFailure { error ->
                    val message = when (error) {
                        is ShareStatusException -> when (error.status) {
                            401, 403, 404 -> "The share link was rejected. Check that sharing is on and scan the current pairing QR."
                            409 -> "The shared folder changed. Reloading it…"
                            else -> "The sharing device returned HTTP ${error.status}. Check the shared folder and try again."
                        }
                        is ResponseTooLargeException -> "This folder has too many entries to open. Share a smaller folder and try again."
                        is JSONException -> "The sharing device returned an unreadable file list."
                        is SecurityException -> "Android blocked local network access. Check Molo Share’s app permissions."
                        else -> "Could not connect. Check that both devices are on the same local network and the host is sharing."
                    }
                    response.put("error", message)
                }
                nativeEvent("list", response.toString())
            }
            "watch_library" -> if (watching.compareAndSet(false, true)) workers.execute {
                val url = data.getString("url")
                try {
                    useHttp(url, retryReadConnection = true, headers = sharingDevice) { connection ->
                        if (connection.responseCode == 200) {
                            val info = JSONObject(connection.inputStream.use { it.readBounded(4096) })
                            nativeEvent("library", info
                                .put("base", data.getString("base"))
                                .put("path", data.opt("path"))
                                .put("id", data.getLong("id"))
                                .toString())
                            watchWorkspace(data.getString("base"))
                        }
                    }
                } catch (_: IOException) {
                    // Recheck the same connection on the next foreground poll.
                } finally {
                    watching.set(false)
                }
            }
            "watch_host_workspace" -> if (watching.compareAndSet(false, true)) workers.execute {
                try {
                    watchWorkspace(peerObject("workspace", peerInput()).getString("url"))
                } catch (_: Exception) {
                    // The party may have ended since this poll was scheduled.
                } finally {
                    watching.set(false)
                }
            }
            "open_download" -> runCatching { downloads.open(data.getString("id")) }.onFailure {
                nativeEvent("error", "This download is unavailable or has no app that can open it.")
            }
            "open_inbox_file" -> {
                val name = data.getString("name")
                startActivity(downloads.openIntent(inboxUri(name), name))
            }
            "notify_received" -> downloads.notify(data.getString("id"), inboxUri(data.getString("name")),
                data.getString("name"), "File received")
            "play" -> {
                val photos = data.optJSONArray("photos")
                if (photos != null && photos.length() > 1) {
                    val sources = List(photos.length()) { index ->
                        photos.getJSONObject(index).let { PhotoSource(it.getString("name"), it.getString("url")) }
                    }
                    val session = PhotoSessions.store(sources)
                    startActivity(Intent(this, PlayerActivity::class.java).putExtra("photoSession", session)
                        .putExtra("url", data.getString("url")).putExtra("name", data.getString("name"))
                        .putExtra("image", true))
                } else {
                    preview(data.getString("name"), data.getString("url"), null, data.optBoolean("image"),
                        data.optLong("bytes", -1))
                }
            }
            "thumbnail" -> loadThumbnail(data)
            "preview_received" -> preview(data.getString("name"), null, receivedFile)
            "preview_inbox" -> preview(data.getString("name"), null, inboxFile(data.getString("name")).absolutePath)
            "download", "save_received", "save_inbox" -> if (!activePicker) {
                saveUrl = data.optString("url").ifEmpty { null }
                openAfterSave = data.optBoolean("openAfterSave")
                pendingSaveName = data.getString("name")
                saveSource = when (kind) {
                    "save_received" -> receivedFile ?: throw IOException("The received file is unavailable")
                    "save_inbox" -> inboxFile(pendingSaveName!!).absolutePath
                    else -> null
                }
                val extension = pendingSaveName!!.substringAfterLast('.', "").lowercase()
                val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension) ?: "application/octet-stream"
                activePicker = true
                startActivityForResult(Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
                    .setType(mime).putExtra(Intent.EXTRA_TITLE, pendingSaveName), SAVE)
            }
            "wifi_on" -> {
                requestDownloadNotifications()
                peerWorker.execute { runPeer("wifi_error") { startWifi() } }
            }
            "discover" -> discoverShares()
            "remote_diagnostics" -> RemoteDiagnostics.copyLast(this)
            "wifi_off" -> peerWorker.execute { runPeer { stopWifi(); nativeEvent("wifi_off", "") } }
            "wifi_pick" -> pick(WIFI_FILE)
            "optical_pick" -> if (!activePicker) {
                opticalFrameBytes = data.getInt("frameBytes")
                pick(OPTICAL_FILE)
            }
            "clear_optical" -> peerWorker.execute { clearOptical() }
            "inbox" -> peerWorker.execute { runPeer { refreshInbox() } }
            "bluetooth_send" -> withBluetooth {
                bluetooth.cancelReceive()
                nativeEvent("bluetooth_idle", "")
                pick(BLUETOOTH_FILE)
            }
            "bluetooth_receive" -> withBluetooth(::receiveBluetooth)
            "bluetooth_relay" -> withBluetooth(::chooseBluetoothRelayMode)
            "bluetooth_cancel" -> {
                bluetooth.cancelReceive()
                nativeEvent("bluetooth_idle", "")
            }
        }
    }

    private fun pick(code: Int) {
        if (activePicker) return
        activePicker = true
        startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType("*/*"), code)
    }

    @Deprecated("Uses the RuneActivity result bridge")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode !in setOf(SCAN, SAVE, WIFI_FILE, OPTICAL_FILE, BLUETOOTH_FILE, BLUETOOTH_RELAY_FILE)) {
            super.onActivityResult(requestCode, resultCode, data)
            return
        }
        activePicker = false
        if (resultCode != RESULT_OK || data == null) return
        when (requestCode) {
            SCAN -> {
                data.getStringExtra("remote")?.let {
                    startActivity(Intent(this, RemoteActivity::class.java).putExtra("remote", it))
                    return
                }
                data.getStringExtra("pair")?.let { nativeEvent("pair", it) }
                val file = data.getStringExtra("file")
                val name = data.getStringExtra("name")
                if (file != null && name != null) {
                    receivedFile?.let { File(it).delete() }
                    receivedFile = file
                    nativeEvent("received", JSONArray().put(name).put(File(file).length()).toString())
                }
            }
            SAVE -> {
                val uri = data.data ?: return
                runCatching {
                    val allowed = data.flags and (Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
                    contentResolver.takePersistableUriPermission(uri, allowed)
                }
                val url = saveUrl
                val name = pendingSaveName ?: "File"
                val source = saveSource
                val open = openAfterSave
                nativeEvent("notice", "Saving $name…")
                requestDownloadNotifications()
                workers.execute { save(uri, url, source, name, open) }
            }
            WIFI_FILE -> data.data?.let { uri ->
                requestDownloadNotifications()
                nativeEvent("notice", "Preparing the shared file…")
                peerWorker.execute { runPeer { shareWifiFile(uri) } }
            }
            OPTICAL_FILE -> data.data?.let { uri ->
                val frameBytes = opticalFrameBytes
                nativeEvent("optical_preparing", "")
                peerWorker.execute { runPeer("optical_error") { prepareOptical(uri, frameBytes) } }
            }
            BLUETOOTH_FILE -> data.data?.let { uri -> withBluetooth { chooseBluetoothDevice(it, uri) } }
            BLUETOOTH_RELAY_FILE -> data.data?.let { uri -> withBluetooth { findBluetoothRelay(it, uri) } }
        }
    }

    private fun nameFor(uri: Uri): String = contentResolver
        .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        } ?: "received-file"

    private fun open(uri: Uri) = contentResolver.openInputStream(uri) ?: throw IOException("Could not read the file.")

    private fun runPeer(error: String = "error", work: () -> Unit) {
        runCatching(work).onFailure { nativeEvent(error, it.localizedMessage ?: "The transfer could not start.") }
    }

    private fun peerInput(): JSONObject =
        JSONObject().put("inbox", inbox.absolutePath).put("ip", localShareAddress(this))

    private fun peerObject(operation: String, input: JSONObject = peerInput()): JSONObject =
        JSONObject(nativePeer(operation, input.toString())).also {
            if (it.has("error")) throw IOException(it.getString("error"))
        }

    private fun startWifi(
        root: File = wifiRoot ?: Files.createTempDirectory(cacheDir.toPath(), "molo-share-").toFile(),
        address: String? = localShareAddress(this),
    ) {
        try {
            val result = peerObject("wifi_on", JSONObject().put("inbox", inbox.absolutePath)
                .put("ip", address).put("root", root.absolutePath))
            wifiRoot = root
            wifiAddress = address
            nativeEvent("wifi_link", result.toString())
        } catch (error: Exception) {
            if (root != wifiRoot) root.deleteRecursively()
            throw error
        }
    }

    private fun getHostNetworkCallback() = object : ConnectivityManager.NetworkCallback() {
        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) = refresh()
        override fun onLost(network: Network) = refresh()

        private fun refresh() {
            runOnUiThread {
                if (!isDestroyed && !isFinishing && !peerWorker.isShutdown) {
                    peerWorker.execute { runPeer { refreshHostAddress() } }
                }
            }
        }
    }

    private fun refreshHostAddress(restored: Boolean = false) {
        val root = wifiRoot ?: return
        val address = localShareAddress(this)
        if (!restored && address == wifiAddress) return
        if (address != null) {
            startWifi(root, address)
        } else {
            wifiAddress = null
            nativeEvent("wifi_unavailable", "")
        }
    }

    private fun discoverShares() {
        if (searchingShares) return
        searchingShares = true
        nativeEvent("notice", "Scanning the local network…")
        peerWorker.execute {
            val result = runCatching { peerObject("discover", JSONObject()).getJSONArray("sessions") }
            runOnUiThread {
                searchingShares = false
                if (isFinishing || isDestroyed) return@runOnUiThread
                result.onSuccess { sessions ->
                    if (sessions.length() == 0) {
                        nativeEvent("notice", "No active shares found. Start sharing on the other device and scan again.")
                        return@onSuccess
                    }
                    nativeEvent("notice", "")
                    val labels = Array(sessions.length()) { index ->
                        val session = sessions.getJSONObject(index)
                        "${session.getString("name")} · ${session.getString("address")}"
                    }
                    AlertDialog.Builder(this).setTitle("Nearby shares")
                        .setItems(labels) { _, selected ->
                            val address = sessions.getJSONObject(selected).getString("address")
                            promptSharePassword(address, labels[selected])
                        }
                        .setNegativeButton("Cancel", null)
                        .show()
                }.onFailure { nativeEvent("error", it.localizedMessage ?: "Could not scan the local network.") }
            }
        }
    }

    private fun promptSharePassword(address: String, label: String) {
        val password = EditText(this).apply {
            hint = "Join code"
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            filters = arrayOf(InputFilter.LengthFilter(12))
            setSingleLine()
        }
        val dialog = AlertDialog.Builder(this).setTitle(label)
            .setMessage("Enter the code shown on the sharing device.")
            .setView(password)
            .setNegativeButton("Cancel", null)
            .setPositiveButton("Connect", null)
            .create()
        dialog.setOnShowListener {
            password.requestFocus()
            val connect = dialog.getButton(AlertDialog.BUTTON_POSITIVE)
            connect.setOnClickListener {
                val value = password.text.toString().trim()
                if (!value.matches(Regex("[2-9A-HJ-NP-Za-hj-np-z]{8}|[0-9a-fA-F]{12}"))) {
                    password.error = "Enter the join code shown on the sharing device."
                    return@setOnClickListener
                }
                connect.isEnabled = false
                password.isEnabled = false
                peerWorker.execute {
                    val result = runCatching { joinDiscoveredShare(address, value) }
                    runOnUiThread {
                        if (!dialog.isShowing || isFinishing || isDestroyed) return@runOnUiThread
                        result.onSuccess { link ->
                            dialog.dismiss()
                            nativeEvent("pair", link)
                        }.onFailure {
                            connect.isEnabled = true
                            password.isEnabled = true
                            password.error = it.localizedMessage ?: "Could not open this share."
                        }
                    }
                }
            }
        }
        dialog.show()
    }

    private fun joinDiscoveredShare(address: String, password: String): String {
        val origin = "http://$address"
        // This POST only looks up the share link, so it can be retried on another route.
        val path = useHttp(
            "$origin/discovery/join",
            retryReadConnection = true,
            prepare = { connection ->
                connection.requestMethod = "POST"
                connection.doOutput = true
                connection.readTimeout = 5000
                connection.setRequestProperty("Content-Type", "application/octet-stream")
                connection.outputStream.use { it.write(password.toByteArray(Charsets.US_ASCII)) }
            },
        ) { connection ->
            when (connection.responseCode) {
                200 -> DataInputStream(connection.inputStream).use { input ->
                    val link = ByteArray(36)
                    input.readFully(link)
                    if (input.read() != -1) throw IOException("The device returned an invalid share link.")
                    String(link, Charsets.US_ASCII)
                }
                403 -> throw IOException("Incorrect join code.")
                else -> throw IOException("Could not open this share. Check that sharing is on and scan again.")
            }
        }
        if (!path.matches(Regex("/s/[0-9a-f]{32}/"))) throw IOException("The device returned an invalid share link.")
        return "$origin$path"
    }

    private fun stopWifi() {
        peerObject("wifi_off", JSONObject())
        wifiRoot?.deleteRecursively()
        wifiRoot = null
        wifiAddress = null
    }

    private fun shareWifiFile(uri: Uri) {
        val name = safeFileName(nameFor(uri))
        val temporary = File.createTempFile("molo-share-", ".part", cacheDir)
        try {
            open(uri).use { input -> temporary.outputStream().use { input.copyTo(it) } }
            val root = wifiRoot ?: Files.createTempDirectory(cacheDir.toPath(), "molo-share-").toFile()
            try {
                Files.move(temporary.toPath(), root.resolve(name).toPath())
            } catch (_: FileAlreadyExistsException) {
                Files.move(temporary.toPath(), root.resolve("${UUID.randomUUID().toString().take(8)}-$name").toPath())
            }
            if (wifiRoot == null) startWifi(root)
            nativeEvent("notice", "Sharing $name over Wi-Fi.")
        } finally {
            temporary.delete()
        }
    }

    private fun prepareOptical(uri: Uri, frameBytes: Int) {
        clearOptical()
        val file = File.createTempFile("molo-send-", ".transfer", cacheDir)
        opticalSource = file
        try {
            open(uri).use { input -> file.outputStream().use { input.copyTo(it) } }
            peerObject("optical", peerInput().put("path", file.absolutePath)
                .put("name", safeFileName(nameFor(uri))).put("host", Build.MODEL).put("frameBytes", frameBytes))
            nativeEvent("optical_ready", "")
        } catch (error: Exception) {
            clearOptical()
            throw error
        }
    }

    private fun clearOptical() {
        peerObject("optical_off", JSONObject())
        opticalSource?.delete()
        opticalSource = null
    }

    private fun refreshInbox() {
        val data = nativePeer("inbox", peerInput().toString())
        if (data.startsWith("[")) nativeEvent("inbox", data)
        else throw IOException(JSONObject(data).optString("error", "Could not read the inbox."))
    }

    private fun inboxFile(name: String): File {
        val file = inbox.resolve(name).canonicalFile
        check(file.parentFile == inbox.canonicalFile && file.isFile) { "The inbox file is unavailable." }
        return file
    }

    private fun preview(name: String, url: String?, local: String?, image: Boolean = imageName(name), bytes: Long = -1) {
        if (url == null && (local == null || !File(local).isFile)) {
            nativeEvent("error", "The received file is unavailable.")
            return
        }
        startActivity(Intent(this, PlayerActivity::class.java).putExtra("url", url)
            .putExtra("local", local).putExtra("name", name).putExtra("image", image).putExtra("bytes", bytes))
    }

    private fun loadThumbnail(data: JSONObject) {
        val url = data.optString("url").ifEmpty { null }
        val folder = data.optString("folder").ifEmpty { null }
        val local = when {
            url != null || folder != null -> null
            data.optBoolean("received") -> receivedFile?.let(::File) ?: return
            else -> runCatching { inboxFile(data.getString("name")) }.getOrNull() ?: return
        }
        thumbnails.execute {
            val bitmap = runCatching {
                if (folder != null) folderThumbnail(folder, data.getString("file"))
                else thumbnail(url, local, data.getBoolean("video"), data.getLong("bytes"))
            }
                .getOrNull() ?: return@execute
            try {
                val width = bitmap.width
                val height = bitmap.height
                val argb = IntArray(width * height)
                bitmap.getPixels(argb, 0, width, 0, 0, width, height)
                val rgba = ByteArray(argb.size * 4)
                argb.forEachIndexed { index, color ->
                    val offset = index * 4
                    rgba[offset] = (color shr 16).toByte()
                    rgba[offset + 1] = (color shr 8).toByte()
                    rgba[offset + 2] = color.toByte()
                    rgba[offset + 3] = (color ushr 24).toByte()
                }
                nativeThumbnail(data.getString("key"), width, height, rgba)
            } finally {
                bitmap.recycle()
            }
        }
    }

    private fun folderThumbnail(listing: String, fileEndpoint: String): android.graphics.Bitmap? {
        val entries = useHttp(listing, retryReadConnection = true) { response ->
            response.checkStatus()
            JSONArray(response.inputStream.use { it.readBounded(8 * 1024 * 1024) })
        }
        val media = (0 until entries.length()).mapNotNull(entries::optJSONObject)
            .filter { !it.optBoolean("directory") && (it.optBoolean("video") || it.optBoolean("image") || imageName(it.optString("name"))) }
            .sortedByDescending { it.optBoolean("video") }
        for (entry in media) {
            if (Thread.currentThread().isInterrupted) return null
            val url = Uri.parse(fileEndpoint).buildUpon()
                .appendQueryParameter("path", entry.getString("path")).build().toString()
            runCatching { thumbnail(url, null, entry.optBoolean("video"), entry.getLong("bytes")) }
                .getOrNull()?.let { return it }
        }
        return null
    }

    private fun withBluetooth(action: (BluetoothAdapter) -> Unit) {
        if (Build.VERSION.SDK_INT >= 31 &&
            checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) != PackageManager.PERMISSION_GRANTED) {
            if (bluetoothPermissionAction == null) {
                bluetoothPermissionAction = { withBluetooth(action) }
                requestPermissions(arrayOf(Manifest.permission.BLUETOOTH_CONNECT), BLUETOOTH_PERMISSION)
            }
            return
        }
        val adapter = getSystemService(BluetoothManager::class.java)?.adapter
        when {
            adapter == null -> nativeEvent("error", "This phone does not support Bluetooth transfers.")
            !adapter.isEnabled -> startActivity(Intent(Settings.ACTION_BLUETOOTH_SETTINGS))
            else -> action(adapter)
        }
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<String>, grants: IntArray) {
        super.onRequestPermissionsResult(code, permissions, grants)
        if (code == DOWNLOAD_NOTIFICATIONS) {
            downloads.permissionResult(grants.firstOrNull() == PackageManager.PERMISSION_GRANTED)
            return
        }
        if (code != BLUETOOTH_PERMISSION) return
        val action = bluetoothPermissionAction
        bluetoothPermissionAction = null
        if (grants.firstOrNull() == PackageManager.PERMISSION_GRANTED) action?.invoke()
        else nativeEvent("error", "Allow nearby device access to transfer over Bluetooth.")
    }

    private fun chooseBluetoothDevice(adapter: BluetoothAdapter, uri: Uri) {
        val devices = adapter.bondedDevices.toList().sortedBy { it.name ?: it.address }
        if (devices.isEmpty()) {
            AlertDialog.Builder(this).setTitle("Pair the two phones first")
                .setMessage("Open Android Bluetooth settings to pair the phones, then try sending again.")
                .setNegativeButton("Cancel", null)
                .setPositiveButton("Bluetooth settings") { _, _ -> startActivity(Intent(Settings.ACTION_BLUETOOTH_SETTINGS)) }
                .show()
            return
        }
        val labels = devices.map { it.name ?: it.address }.toTypedArray()
        AlertDialog.Builder(this).setTitle("Send to another phone")
            .setItems(labels) { _, selected ->
                val name = safeFileName(nameFor(uri))
                if (bluetooth.send(devices[selected], name, { open(uri) }) { result ->
                    result.onSuccess { nativeEvent("notice", "Sent $name over Bluetooth.") }
                        .onFailure { nativeEvent("error", "On the other phone, open Host and tap Receive via Bluetooth, then try again.") }
                }) nativeEvent("notice", "Sending $name over Bluetooth…")
            }.setNegativeButton("Cancel", null).show()
    }

    private fun receiveBluetooth(adapter: BluetoothAdapter) {
        requestDownloadNotifications()
        var progress: ReceiveProgress? = null
        bluetooth.listen(adapter, inbox, { nativeEvent("bluetooth_wait", "") }, { name, bytes ->
            val transfer = progress ?: ReceiveProgress("bluetooth", name) { event -> nativeEvent("transfer", event) }
                .also { progress = it }
            transfer.report(bytes)
        }) { result ->
            nativeEvent("bluetooth_idle", "")
            result.onSuccess(::bluetoothReceived)
                .onFailure { nativeEvent("error", "No Bluetooth file was received. Check that the phones are paired and try again.") }
        }
    }

    private fun bluetoothReceived(file: File) {
        nativeEvent("notice", "Received ${file.name} over Bluetooth.")
        nativeEvent("peer_received", JSONArray().put(file.name).put(file.length()).toString())
        downloads.notify(UUID.randomUUID().toString(), inboxUri(file.name), file.name, "File received")
        runPeer { refreshInbox() }
    }

    private fun chooseBluetoothRelayMode(adapter: BluetoothAdapter) {
        AlertDialog.Builder(this).setTitle("Bluetooth relay")
            .setItems(arrayOf("Send through a relay", "Receive through a relay", "Relay for other phones")) { _, choice ->
                when (choice) {
                    0 -> pick(BLUETOOTH_RELAY_FILE)
                    1 -> listenForBluetoothRelay(adapter, receive = true)
                    2 -> listenForBluetoothRelay(adapter, receive = false)
                }
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    private fun listenForBluetoothRelay(adapter: BluetoothAdapter, receive: Boolean) {
        if (receive) requestDownloadNotifications()
        val title = if (receive) "Receive through a relay" else "Relaying for other phones"
        val ready = if (receive) "Waiting for a sender through a paired relay…"
            else "Paired phones can send files through this phone. Keep this screen open until the transfer finishes."
        val dialog = relayDialog(title, "Starting Bluetooth…", "Stop")
        var reported = 0L
        val started = bluetoothRelay.listen(adapter, if (receive) inbox else null, {
            runOnUiThread { if (dialog.isShowing) dialog.setMessage(ready) }
        }, { name, bytes ->
            if (bytes == 0L || bytes - reported >= 256 * 1024) {
                reported = bytes
                val size = android.text.format.Formatter.formatShortFileSize(this, bytes)
                runOnUiThread { if (dialog.isShowing) dialog.setMessage("Receiving $name…\n$size received") }
            }
        }) { result ->
            runOnUiThread {
                if (!finishRelayDialog(dialog)) return@runOnUiThread
                result.onSuccess { file -> file?.let(::bluetoothReceived) }
                    .onFailure { nativeEvent("error", "Could not keep Bluetooth relay open. Check that Bluetooth is on.") }
            }
        }
        if (!started) finishRelayDialog(dialog)
    }

    private fun findBluetoothRelay(adapter: BluetoothAdapter, uri: Uri) {
        val dialog = relayDialog("Finding receivers", "Checking paired phones for Bluetooth relays…", "Cancel")
        val started = bluetoothRelay.find(adapter) { result ->
            runOnUiThread {
                if (!finishRelayDialog(dialog)) return@runOnUiThread
                val routes = result.getOrDefault(emptyList())
                if (routes.isEmpty()) {
                    nativeEvent("error", "No receivers found. Enable Relay for other phones on the middle phone and Receive through a relay on the destination.")
                    return@runOnUiThread
                }
                val paired = adapter.bondedDevices.associateBy { it.address }
                val labels = routes.map { route ->
                    val first = paired[route.hops.first()]
                    val via = first?.name ?: route.hops.first()
                    val extra = route.hops.size - 2
                    if (extra == 0) "${route.name} via $via"
                    else "${route.name} via $via (+$extra)"
                }.toTypedArray()
                AlertDialog.Builder(this).setTitle("Send through a relay")
                    .setItems(labels) { _, selected -> sendThroughBluetoothRelay(adapter, uri, routes[selected]) }
                    .setNegativeButton("Cancel", null)
                    .show()
            }
        }
        if (!started) finishRelayDialog(dialog)
    }

    private fun sendThroughBluetoothRelay(adapter: BluetoothAdapter, uri: Uri, route: BluetoothRelay.Route) {
        val name = safeFileName(nameFor(uri))
        val dialog = relayDialog("Sending through Bluetooth", "Sending $name to ${route.name}…", "Cancel")
        val started = bluetoothRelay.send(adapter, route, name, { open(uri) }) { result ->
            runOnUiThread {
                if (!finishRelayDialog(dialog)) return@runOnUiThread
                result.onSuccess { nativeEvent("notice", "Sent $name to ${route.name} through Bluetooth.") }
                    .onFailure { nativeEvent("error", "Delivery could not be confirmed. Check that the receiver and relay phones are still waiting, then try again.") }
            }
        }
        if (!started) finishRelayDialog(dialog)
    }

    private fun relayDialog(title: String, message: String, stop: String): AlertDialog =
        AlertDialog.Builder(this).setTitle(title).setMessage(message).setNegativeButton(stop, null)
            .show().also { dialog ->
                dialog.setCanceledOnTouchOutside(false)
                dialog.window?.addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                dialog.setOnDismissListener { bluetoothRelay.stop() }
            }

    private fun finishRelayDialog(dialog: AlertDialog): Boolean {
        if (isDestroyed || !dialog.isShowing) return false
        dialog.setOnDismissListener(null)
        dialog.dismiss()
        return true
    }

    private fun requestDownloadNotifications() {
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            val consent = getSharedPreferences("molo-downloads", MODE_PRIVATE)
            if (!consent.getBoolean("asked", false)) {
                consent.edit().putBoolean("asked", true).apply()
                downloads.awaitPermission()
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), DOWNLOAD_NOTIFICATIONS)
            }
        }
    }

    private fun watchWorkspace(base: String) {
        workspacePresence.watch(base, sharingDevice) {
            nativeEvent("party_files", it.toString())
            if (it.has("directId")) runOnUiThread {
                if (!isFinishing && !isDestroyed && hasWindowFocus()) requestDownloadNotifications()
            }
        }
    }

    private fun save(uri: Uri, url: String?, local: String?, name: String, open: Boolean) {
        val id = UUID.randomUUID().toString()
        val progress = ReceiveProgress(id, name) { event -> nativeEvent("transfer", event) }
        runCatching {
            contentResolver.openOutputStream(uri, "wt")?.use { out ->
                if (url == null) {
                    val file = File(local ?: throw IOException("Missing received file"))
                    file.inputStream().use { progress.copy(it, out, file.length()) }
                } else {
                    useHttp(url, retryReadConnection = true) { connection ->
                        connection.checkStatus()
                        val copied = connection.inputStream.use { progress.copy(it, out, connection.contentLengthLong) }
                        if (connection.contentLengthLong >= 0 && copied != connection.contentLengthLong) {
                            throw IOException("Incomplete download")
                        }
                        copied
                    }
                }
            } ?: throw IOException("Could not open destination")
        }.onSuccess { copied ->
            nativeEvent("downloads", downloads.record(id, uri, name, copied).toString())
            if (open) runOnUiThread {
                if (!isFinishing && !isDestroyed && hasWindowFocus()) {
                    startActivity(downloads.openIntent(uri, name))
                }
            }
        }
            .onFailure {
                runCatching { android.provider.DocumentsContract.deleteDocument(contentResolver, uri) }
                nativeEvent("error", "Could not save $name. Check the connection and try again.")
            }
        nativeEvent("transfer_end", id)
    }

    companion object {
        private const val SCAN = 1001
        private const val SAVE = 1002
        private const val WIFI_FILE = 1004
        private const val OPTICAL_FILE = 1005
        private const val BLUETOOTH_FILE = 1006
        private const val BLUETOOTH_PERMISSION = 1007
        private const val BLUETOOTH_RELAY_FILE = 1009
        private const val DOWNLOAD_NOTIFICATIONS = 1008
        private val workers = Executors.newFixedThreadPool(3)
    }
}

internal fun imageName(name: String): Boolean =
    name.substringAfterLast('.', "").lowercase() in setOf("jpg", "jpeg", "png", "gif", "webp", "bmp", "avif", "heic", "heif")

internal fun HttpURLConnection.checkStatus() {
    val status = responseCode
    if (status !in 200..299) throw ShareStatusException(status)
}

internal class ShareStatusException(val status: Int, message: String = "HTTP $status") : IOException(message)

private class ResponseTooLargeException : IOException("Response is too large")

internal fun java.io.InputStream.readBounded(limit: Int): String {
    val output = java.io.ByteArrayOutputStream()
    val buffer = ByteArray(8192)
    while (true) {
        val count = read(buffer)
        if (count < 0) break
        if (output.size() + count > limit) throw ResponseTooLargeException()
        output.write(buffer, 0, count)
    }
    return output.toString("UTF-8")
}
