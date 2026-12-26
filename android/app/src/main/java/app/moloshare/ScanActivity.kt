package app.moloshare

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.hardware.camera2.CameraManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.text.NumberFormat
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

@Suppress("DEPRECATION")
class ScanActivity : Activity() {
    private lateinit var preview: SurfaceView
    private lateinit var guides: ScanGuides
    private lateinit var message: TextView
    private lateinit var actionButton: Button
    private lateinit var scanAgain: Button
    private lateinit var repairButton: Button
    private lateinit var progress: ProgressBar
    private val reader = QRCodeReader()
    private val worker = Executors.newSingleThreadExecutor()
    private val recovery = Executors.newSingleThreadExecutor()
    private val handler = Handler(Looper.getMainLooper())
    private val repairing = AtomicBoolean()
    private val finished = AtomicBoolean()
    private var camera: ScanCamera? = null
    private var decodePending = false
    private var active = false
    private var askedPermission = false
    private var awaitingChoice = false
    private var receiving = false
    private var firstFrameAt = 0L
    private var lastRepairAt = 0L
    private var lastProgressAt = 0L
    private var count = -1L
    private var initialBytes = 0L
    private var lastProgressShownAt = 0L
    private val numberFormat = NumberFormat.getIntegerInstance()
    private var outputFile: File? = null
    private var bitmapFile: File? = null
    private var handedOff = false

    override fun onCreate(savedInstanceState: Bundle?) {
        setTheme(Appearance.theme(this))
        super.onCreate(savedInstanceState)
        Appearance.applyBars(this)
        window.addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        preview = SurfaceView(this)
        guides = ScanGuides(this).apply {
            visibility = View.INVISIBLE
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
        message = TextView(this).apply {
            text = SCAN_PROMPT
            textSize = 15f
            setTextColor(Appearance.secondary(this@ScanActivity))
            accessibilityLiveRegion = android.view.View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        val title = TextView(this).apply {
            text = "Scan QR"
            textSize = 20f
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            setTextColor(Appearance.foreground(this@ScanActivity))
        }
        val close = iconControl(R.drawable.glyph_dismiss, "Close scanner").apply {
            setOnClickListener { finish() }
        }
        actionButton = scannerButton(primary = true).apply {
            visibility = android.view.View.GONE
        }
        scanAgain = scannerButton().apply {
            text = "Scan again"
            visibility = android.view.View.GONE
            setOnClickListener {
                clearChoice()
                message.text = SCAN_PROMPT
            }
        }
        repairButton = scannerButton().apply {
            text = "Recover over Wi-Fi"
            visibility = android.view.View.GONE
            setOnClickListener { requestRepair(manual = true) }
        }
        progress = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 1000
            visibility = android.view.View.GONE
            contentDescription = "File transfer progress"
        }
        val caption = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(18), dp(14), dp(18), dp(18))
            setBackgroundColor(Appearance.canvas(this@ScanActivity))
            addView(message)
            addView(progress, spacedAction(height = dp(12)))
            addView(actionButton, spacedAction())
            addView(scanAgain, spacedAction())
            addView(repairButton, spacedAction())
        }
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Appearance.canvas(this@ScanActivity))
            addView(LinearLayout(this@ScanActivity).apply {
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(18), dp(4), dp(10), dp(4))
                addView(title, LinearLayout.LayoutParams(0, -2, 1f))
                addView(close, LinearLayout.LayoutParams(dp(48), dp(48)))
            }, LinearLayout.LayoutParams(-1, -2))
            addView(FrameLayout(this@ScanActivity).apply {
                setBackgroundColor(Color.BLACK)
                addView(preview, FrameLayout.LayoutParams(-1, -1))
                addView(guides, FrameLayout.LayoutParams(-1, -1))
            }, LinearLayout.LayoutParams(-1, 0, 1f).apply {
                marginStart = dp(10)
                marginEnd = dp(10)
            })
            addView(caption, LinearLayout.LayoutParams(-1, -2))
        })
        preview.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) { prepareCamera() }
            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
                camera?.surfaceChanged()
            }
            override fun surfaceDestroyed(holder: SurfaceHolder) { closeCamera() }
        })
        outputFile = savedInstanceState?.getString("output")?.let(::File)
        bitmapFile = savedInstanceState?.getString("bitmap")?.let(::File)
        receiving = outputFile != null && JSONObject(nativeOptical("active", "")).optBoolean("active")
    }

    private fun spacedAction(height: Int = -2) = LinearLayout.LayoutParams(-1, height).apply {
        topMargin = dp(10)
    }

    private fun scannerButton(primary: Boolean = false): Button {
        val dark = Appearance.dark(this)
        val fill = when {
            primary -> Appearance.accent(this)
            dark -> 0xff292633.toInt()
            else -> Color.WHITE
        }
        val textColor = when {
            primary && dark -> 0xff27183a.toInt()
            primary -> Color.WHITE
            else -> Appearance.foreground(this)
        }
        val shape = GradientDrawable().apply {
            cornerRadius = dp(12).toFloat()
            setColor(fill)
            if (!primary) setStroke(dp(1), if (dark) 0xff4b4457.toInt() else 0xffd5cde4.toInt())
        }
        val ripple = ColorStateList.valueOf(if (primary && !dark) 0x33ffffff else 0x336928d5)
        return Button(this).apply {
            isAllCaps = false
            textSize = 15f
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            setTextColor(ColorStateList(
                arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()),
                intArrayOf(Appearance.secondary(this@ScanActivity), textColor),
            ))
            background = RippleDrawable(ripple, shape, null)
            stateListAnimator = null
            minHeight = dp(48)
            setPadding(dp(14), dp(10), dp(14), dp(10))
        }
    }

    private fun prepareReceiver(): Boolean {
        if (outputFile?.isFile == true && bitmapFile?.isFile == true &&
            JSONObject(nativeOptical("active", "")).optBoolean("active")) return true
        outputFile?.delete()
        bitmapFile?.delete()
        return runCatching {
            outputFile = File.createTempFile("molo-qr-", ".transfer", cacheDir)
            bitmapFile = File.createTempFile("molo-qr-", ".bitmap", cacheDir)
            val paths = JSONObject().put("output", outputFile!!.absolutePath)
                .put("bitmap", bitmapFile!!.absolutePath)
            JSONObject(nativeOptical("reset", paths.toString())).optBoolean("active")
        }.getOrDefault(false)
    }

    override fun onResume() {
        super.onResume()
        active = true
        prepareCamera()
        handler.post(repairTimer)
        if (receiving && !finished.get()) {
            worker.execute {
                val status = JSONObject(nativeOptical("status", ""))
                runOnUiThread { if (active) showStatus(status) }
            }
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString("output", outputFile?.absolutePath)
        outState.putString("bitmap", bitmapFile?.absolutePath)
    }

    override fun onPause() {
        active = false
        handler.removeCallbacks(repairTimer)
        closeCamera()
        super.onPause()
    }

    override fun onDestroy() {
        worker.shutdownNow()
        recovery.shutdownNow()
        if (!isChangingConfigurations && outputFile != null) {
            nativeOptical("close", "")
            bitmapFile?.delete()
            if (!handedOff) outputFile?.delete()
        }
        super.onDestroy()
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<String>, grants: IntArray) {
        super.onRequestPermissionsResult(code, permissions, grants)
        if (code != CAMERA_PERMISSION) return
        if (grants.firstOrNull() == PackageManager.PERMISSION_GRANTED) {
            prepareCamera()
        } else {
            message.text = "Camera permission is needed to scan. Enable it in Android Settings and reopen the scanner."
        }
    }

    private fun prepareCamera() {
        if (!active || camera != null || !preview.holder.surface.isValid || finished.get()) return
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            if (!askedPermission) {
                askedPermission = true
                requestPermissions(arrayOf(Manifest.permission.CAMERA), CAMERA_PERMISSION)
            }
            return
        }
        val manager = getSystemService(CameraManager::class.java)
        if (manager == null) {
            cameraUnavailable()
            return
        }
        val session = ScanCamera(
            manager,
            preview.holder,
            handler,
            canDecode = { active && !isFinishing && !finished.get() && !decodePending && !awaitingChoice },
            onPreviewReady = ::updateGuides,
            onFrame = ::decodeFrame,
            onFailure = ::cameraUnavailable,
        )
        camera = session
        session.open()
    }

    private fun cameraUnavailable() {
        closeCamera()
        message.text = "Camera unavailable. Close other camera apps and reopen the scanner."
    }

    private fun closeCamera() {
        camera?.close()
        camera = null
        updateGuides()
    }

    private fun updateGuides() {
        guides.visibility = if (camera?.previewReady == true && !awaitingChoice && !finished.get())
            View.VISIBLE else View.INVISIBLE
    }

    private fun decodeFrame(buffer: ByteArray, width: Int, height: Int) {
        val source = camera ?: return
        decodePending = true
        worker.execute {
            try {
                val result = readQr(buffer, width, height)
                runOnUiThread {
                    decodePending = false
                    if (result != null && active && !isFinishing && !finished.get() && camera === source) {
                        acceptCode(result)
                    }
                }
            } catch (_: RuntimeException) {
                runOnUiThread { decodePending = false }
            }
        }
    }

    private fun acceptCode(code: String) {
        val setup = code.startsWith("MOLOSTART:")
        if (setup || code.startsWith("MOLO1:")) {
            if (receiving) {
                if (!setup) receiveFrame(code, false)
            } else {
                val info = JSONObject(nativeOptical("inspect", code))
                when {
                    info.has("error") -> message.text = info.getString("error")
                    !info.has("name") -> message.text =
                        "Offline transfer detected. Keep the camera on the looping QR for file details."
                    else -> offerChoice(
                        "Receive ${info.getString("name")}? Keep the camera on the sender’s screen.",
                        "Receive file",
                    ) {
                        if (prepareReceiver()) {
                            clearChoice()
                            receiving = true
                            receiveFrame(code, setup)
                        } else {
                            message.text = "Could not open temporary storage for this transfer."
                        }
                    }
                }
            }
            return
        }
        if (receiving) return
        when {
            RemotePairing.parse(code) != null -> offerChoice("Open Remote Control for this PC?", "Open Remote Control") {
                finishWithCode("remote", code)
            }
            nativePairLink(code) -> offerChoice("Join this sharing party?", "Join party") {
                finishWithCode("pair", code)
            }
            else -> message.text = SCAN_PROMPT
        }
    }

    private fun receiveFrame(code: String, setup: Boolean) {
        decodePending = true
        worker.execute {
            val status = JSONObject(nativeOptical(if (setup) "setup" else "frame", code))
            runOnUiThread {
                decodePending = false
                if (isFinishing || isDestroyed || finished.get()) return@runOnUiThread
                showStatus(status, setup)
                if (status.has("setup") && !finished.get()) startSender(status)
            }
        }
    }

    private fun offerChoice(prompt: String, label: String, action: () -> Unit) {
        awaitingChoice = true
        updateGuides()
        message.text = prompt
        actionButton.text = label
        actionButton.visibility = android.view.View.VISIBLE
        scanAgain.visibility = android.view.View.VISIBLE
        actionButton.setOnClickListener { action() }
    }

    private fun clearChoice() {
        awaitingChoice = false
        updateGuides()
        actionButton.visibility = android.view.View.GONE
        actionButton.setOnClickListener(null)
        scanAgain.visibility = android.view.View.GONE
    }

    private fun finishWithCode(kind: String, code: String) {
        if (finished.compareAndSet(false, true)) {
            setResult(RESULT_OK, Intent().putExtra(kind, code))
            finish()
        }
    }

    private fun readQr(buffer: ByteArray, width: Int, height: Int): String? {
        val luma = PlanarYUVLuminanceSource(buffer, width, height, 0, 0, width, height, false)
        return try {
            reader.decode(BinaryBitmap(HybridBinarizer(luma)), mapOf(DecodeHintType.TRY_HARDER to true)).text
        } catch (_: ReaderException) {
            null
        } finally {
            reader.reset()
        }
    }

    private fun showStatus(status: JSONObject, setup: Boolean = false) {
        if (finished.get()) return
        if (status.has("error")) {
            message.text = status.getString("error")
            return
        }
        if (!status.has("count")) {
            if (setup || status.optBoolean("active")) {
                message.text = "Offline transfer detected. Waiting for file details…"
            }
            return
        }
        if (!status.isNull("repair")) repairButton.visibility = android.view.View.VISIBLE
        if (setup && status.has("setup") && status.getLong("received") == 0L && !status.optBoolean("complete")) return
        val now = SystemClock.elapsedRealtime()
        val receivedBytes = status.getLong("receivedBytes")
        if (firstFrameAt == 0L) {
            initialBytes = receivedBytes
            firstFrameAt = now
        }
        val received = status.getLong("received")
        if (received < count) return
        if (received > count) {
            count = received
            lastProgressAt = now
        }
        if (lastProgressShownAt == 0L || now - lastProgressShownAt >= 350L) {
            lastProgressShownAt = now
            val total = status.getLong("bytes")
            progress.visibility = android.view.View.VISIBLE
            progress.progress = if (total == 0L) 1000 else (receivedBytes.toDouble() * 1000 / total).toInt().coerceIn(0, 1000)
            val elapsed = now - firstFrameAt
            val rate = if (elapsed >= 1000L) {
                val average = ((receivedBytes - initialBytes).coerceAtLeast(0L) * 1000.0 / elapsed).toLong()
                "Average ${numberFormat.format(average)} B/s"
            } else {
                "Measuring receive rate…"
            }
            val host = status.optString("host").takeUnless { it.isBlank() || it == "null" } ?: "Nearby device"
            message.text = "${status.getString("name")} · $host\n" +
                "${numberFormat.format(receivedBytes)} B received · ${numberFormat.format((total - receivedBytes).coerceAtLeast(0))} B left\n$rate"
        }
        if (status.optBoolean("complete")) {
            finishTransfer(status.getString("name"))
        }
    }

    private var startRequestedFor: String? = null

    private fun startSender(status: JSONObject) {
        val id = status.optString("setup")
        if (id.isEmpty() || id == startRequestedFor || firstFrameAt != 0L) return
        startRequestedFor = id
        val address = status.optString("repair").takeUnless { it.isBlank() || it == "null" }
        val fallback = "Ready to receive. Tap Start playback on the sender and keep the camera pointed at its screen."
        if (address == null) {
            message.text = fallback
            return
        }
        message.text = "Start code scanned. Starting the sender…"
        recovery.execute {
            val started = runCatching {
                useHttp(address + "start") { connection ->
                    connection.requestMethod = "POST"
                    connection.checkStatus()
                }
            }.isSuccess
            runOnUiThread {
                if (active && firstFrameAt == 0L) {
                    message.text = if (started) "Keep the camera pointed at the looping QR." else fallback
                }
            }
        }
    }

    private fun finishTransfer(name: String) {
        if (!finished.compareAndSet(false, true)) return
        message.text = "Verifying received file…"
        closeCamera()
        worker.execute {
            val reply = JSONObject(nativeOptical("verify", ""))
            runOnUiThread {
                if (isFinishing || isDestroyed) return@runOnUiThread
                val saved = outputFile
                if (reply.optBoolean("complete") && saved?.isFile == true) {
                    handedOff = true
                    setResult(RESULT_OK, Intent().putExtra("name", name).putExtra("file", saved.absolutePath))
                    finish()
                } else {
                    message.text = reply.optString("error", "Could not verify the received file. Close the scanner and try again.")
                }
            }
        }
    }

    private val repairTimer = object : Runnable {
        override fun run() {
            if (!active || finished.get()) return
            val now = SystemClock.elapsedRealtime()
            if (firstFrameAt != 0L && now - lastRepairAt > 12_000L &&
                (now - lastProgressAt > 4_000L || now - firstFrameAt > 12_000L)) requestRepair(manual = false)
            handler.postDelayed(this, 1000L)
        }
    }

    private fun localNetwork(): Network? {
        val manager = getSystemService(ConnectivityManager::class.java) ?: return null
        return manager.allNetworks.firstOrNull { network ->
            val capabilities = manager.getNetworkCapabilities(network)
            capabilities?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true ||
                capabilities?.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) == true
        }
    }

    private fun requestRepair(manual: Boolean) {
        val network = localNetwork()
        if (network == null) {
            if (manual) {
                message.text = "Connect both devices to the same Wi-Fi to recover missing frames."
                count = -1L
            }
            return
        }
        if (!repairing.compareAndSet(false, true)) return
        lastRepairAt = SystemClock.elapsedRealtime()
        repairButton.isEnabled = false
        recovery.execute {
            val outcome = runCatching {
                var previous = ""
                // Each request lists only missing chunk indexes and is bounded by the protocol.
                while (!finished.get() && !Thread.currentThread().isInterrupted) {
                    val status = JSONObject(nativeOptical("request", ""))
                    if (status.optBoolean("complete")) break
                    val base = status.optString("repair").takeUnless { it.isBlank() || it == "null" } ?: break
                    val missing = status.optJSONArray("missing")?.takeIf { it.length() > 0 }?.toString() ?: break
                    if (missing == previous) break
                    previous = missing
                    val connection = network.openConnection(URL(base + "repair")) as HttpURLConnection
                    val updated = try {
                        connection.connectTimeout = 2400
                        connection.readTimeout = 3000
                        connection.instanceFollowRedirects = false
                        connection.requestMethod = "POST"
                        connection.doOutput = true
                        connection.setRequestProperty("Content-Type", "application/json")
                        connection.outputStream.use { it.write(missing.toByteArray(Charsets.UTF_8)) }
                        connection.checkStatus()
                        val reply = connection.inputStream.use { it.readBounded(2 * 1024 * 1024) }
                        JSONObject(nativeOptical("repair", reply))
                    } finally {
                        connection.disconnect()
                    }
                    runOnUiThread { if (active) showStatus(updated) }
                    if (updated.optBoolean("complete") || updated.has("error")) break
                }
            }
            repairing.set(false)
            runOnUiThread {
                repairButton.isEnabled = true
                if (active && outcome.isFailure && !finished.get()) {
                    message.text = "Wi-Fi repair is unavailable. Keep scanning the looping QR."
                    count = -1L
                }
            }
        }
    }

    companion object {
        private const val CAMERA_PERMISSION = 240
        private const val SCAN_PROMPT = "Point the camera at a party invite, Remote Control code, or offline transfer."
        init { System.loadLibrary("molo_share") }
        @JvmStatic private external fun nativePairLink(value: String): Boolean
        @JvmStatic private external fun nativeOptical(operation: String, data: String): String
    }
}
