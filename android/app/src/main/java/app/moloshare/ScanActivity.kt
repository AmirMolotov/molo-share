package app.moloshare

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.ImageFormat
import android.hardware.Camera
import android.hardware.camera2.CameraManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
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
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.text.NumberFormat
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

@Suppress("DEPRECATION")
class ScanActivity : Activity() {
    private lateinit var preview: SurfaceView
    private lateinit var message: TextView
    private lateinit var repairButton: Button
    private lateinit var progress: ProgressBar
    private val reader = QRCodeReader()
    private val worker = Executors.newSingleThreadExecutor()
    private val recovery = Executors.newSingleThreadExecutor()
    private val handler = Handler(Looper.getMainLooper())
    private val repairing = AtomicBoolean()
    private val finished = AtomicBoolean()
    private var camera: Camera? = null
    private var pairingCamera: PairingCamera? = null
    private var pairingDecodePending = false
    private var active = false
    private var askedPermission = false
    private var optical = false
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
    private var remote = false

    override fun onCreate(savedInstanceState: Bundle?) {
        setTheme(Appearance.theme(this))
        super.onCreate(savedInstanceState)
        Appearance.applyBars(this)
        optical = intent.getStringExtra("mode") == "optical"
        remote = intent.getStringExtra("mode") == "remote"
        window.addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        preview = SurfaceView(this)
        message = TextView(this).apply {
            text = when {
                optical -> "Scan the start QR on the sender’s screen."
                remote -> "Scan the Remote Control QR on Windows."
                else -> "Point the camera at the pairing QR on the other device."
            }
            textSize = 15f
            setTextColor(Appearance.secondary(this@ScanActivity))
            setPadding(0, dp(8), 0, dp(8))
            accessibilityLiveRegion = android.view.View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        val title = TextView(this).apply {
            text = when {
                optical -> "Scan an offline transfer"
                remote -> "Scan Remote Control QR"
                else -> "Scan pairing QR"
            }
            textSize = 24f
            setTextColor(Appearance.foreground(this@ScanActivity))
        }
        val close = iconControl(R.drawable.glyph_dismiss, "Close scanner").apply {
            setOnClickListener { finish() }
        }
        repairButton = Button(this).apply {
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
            setPadding(dp(18), dp(12), dp(18), dp(12))
            setBackgroundColor(Appearance.canvas(this@ScanActivity))
            addView(title)
            addView(message)
            addView(progress, LinearLayout.LayoutParams(-1, dp(12)))
            addView(LinearLayout(this@ScanActivity).apply {
                gravity = Gravity.END
                addView(repairButton)
                addView(close, LinearLayout.LayoutParams(dp(48), dp(48)).apply { marginStart = dp(8) })
            })
        }
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(FrameLayout(this@ScanActivity).apply {
                setBackgroundColor(Color.BLACK)
                addView(preview, FrameLayout.LayoutParams(-1, -1))
            }, LinearLayout.LayoutParams(-1, 0, 1f))
            addView(caption, LinearLayout.LayoutParams(-1, -2))
        })
        preview.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) { prepareCamera() }
            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
                pairingCamera?.surfaceChanged()
            }
            override fun surfaceDestroyed(holder: SurfaceHolder) { closeCamera() }
        })
        if (optical) {
            outputFile = savedInstanceState?.getString("output")?.let(::File)
            bitmapFile = savedInstanceState?.getString("bitmap")?.let(::File)
            if (outputFile?.isFile != true || bitmapFile?.isFile != true ||
                !JSONObject(nativeOptical("active", "")).optBoolean("active")) {
                outputFile?.delete()
                bitmapFile?.delete()
                runCatching {
                    outputFile = File.createTempFile("molo-qr-", ".transfer", cacheDir)
                    bitmapFile = File.createTempFile("molo-qr-", ".bitmap", cacheDir)
                    val paths = JSONObject().put("output", outputFile!!.absolutePath)
                        .put("bitmap", bitmapFile!!.absolutePath)
                    val result = JSONObject(nativeOptical("reset", paths.toString()))
                    check(result.optBoolean("active"))
                }.onFailure {
                    finished.set(true)
                    message.text = "Could not open temporary storage for this transfer."
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        active = true
        prepareCamera()
        handler.post(repairTimer)
        if (optical && !finished.get()) {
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
        if (optical && !isChangingConfigurations) {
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
        if (!active || camera != null || pairingCamera != null || !preview.holder.surface.isValid || finished.get()) return
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            if (!askedPermission) {
                askedPermission = true
                requestPermissions(arrayOf(Manifest.permission.CAMERA), CAMERA_PERMISSION)
            }
            return
        }
        if (!optical) {
            val manager = getSystemService(CameraManager::class.java)
            if (manager == null) {
                cameraUnavailable()
                return
            }
            val session = PairingCamera(
                manager,
                preview.holder,
                handler,
                canDecode = { active && !isFinishing && !finished.get() && !pairingDecodePending },
                onFrame = ::decodePairingFrame,
                onFailure = ::cameraUnavailable,
            )
            pairingCamera = session
            session.open()
            return
        }
        try {
            val info = Camera.CameraInfo()
            val index = (0 until Camera.getNumberOfCameras()).firstOrNull {
                Camera.getCameraInfo(it, info)
                info.facing == Camera.CameraInfo.CAMERA_FACING_BACK
            }
            if (index == null) {
                message.text = "This device has no rear camera."
                return
            }
            val opened = Camera.open(index)
            camera = opened
            val params = opened.parameters
            params.supportedPreviewSizes.orEmpty()
                .filter { it.width >= 640 && it.height >= 480 }
                .minByOrNull { kotlin.math.abs(it.width * it.height - 1280 * 720) }
                ?.let { params.setPreviewSize(it.width, it.height) }
            params.previewFormat = ImageFormat.NV21
            params.supportedPreviewFpsRange.orEmpty()
                .filter { it.size >= 2 && it[1] >= 30_000 }
                .maxWithOrNull(compareBy({ it[1].coerceAtMost(60_000) }, { -kotlin.math.abs(it[0] - 30_000) }))
                ?.let { params.setPreviewFpsRange(it[0], it[1]) }
            if (Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE in params.supportedFocusModes.orEmpty()) {
                params.focusMode = Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE
            }
            // Some cameras reject a combination of settings despite reporting them individually.
            runCatching { opened.parameters = params }
            val actual = opened.parameters
            check(actual.previewFormat == ImageFormat.NV21)
            val size = actual.previewSize
            val rotation = when (windowManager.defaultDisplay.rotation) {
                Surface.ROTATION_90 -> 90
                Surface.ROTATION_180 -> 180
                Surface.ROTATION_270 -> 270
                else -> 0
            }
            opened.setDisplayOrientation((info.orientation - rotation + 360) % 360)
            opened.setPreviewDisplay(preview.holder)
            opened.setErrorCallback { _, source -> if (camera === source) cameraUnavailable() }
            opened.startPreview()
            requestFrame(opened, size.width, size.height)
        } catch (_: RuntimeException) {
            cameraUnavailable()
        } catch (_: IOException) {
            cameraUnavailable()
        }
    }

    private fun cameraUnavailable() {
        closeCamera()
        message.text = "Camera unavailable. Close other camera apps and reopen the scanner."
    }

    private fun closeCamera() {
        pairingCamera?.close()
        pairingCamera = null
        val opened = camera ?: return
        camera = null
        runCatching { opened.setOneShotPreviewCallback(null) }
        runCatching { opened.setErrorCallback(null) }
        runCatching { opened.stopPreview() }
        runCatching { opened.release() }
    }

    private fun requestFrame(opened: Camera, width: Int, height: Int) {
        if (!active || isFinishing || finished.get() || camera !== opened) return
        try {
            // Let Android allocate a frame for the driver’s actual layout. Decode one at a time.
            opened.setOneShotPreviewCallback { buffer, source ->
                if (!active || isFinishing || finished.get() || camera !== source) return@setOneShotPreviewCallback
                if (buffer == null || buffer.size < width.toLong() * height) {
                    requestFrame(opened, width, height)
                } else {
                    decode(buffer, width, height, opened)
                }
            }
        } catch (_: RuntimeException) {
            cameraUnavailable()
        }
    }

    private fun decodePairingFrame(buffer: ByteArray, width: Int, height: Int) {
        val source = pairingCamera ?: return
        pairingDecodePending = true
        worker.execute {
            try {
                val result = readQr(buffer, width, height) ?: return@execute
                val valid = if (remote) RemotePairing.parse(result) != null else nativePairLink(result)
                runOnUiThread {
                    if (!active || isFinishing || pairingCamera !== source) return@runOnUiThread
                    if (valid && finished.compareAndSet(false, true)) {
                        setResult(RESULT_OK, Intent().putExtra(if (remote) "remote" else "pair", result))
                        finish()
                    } else if (!valid) {
                        message.text = if (remote) "Look for the Remote Control QR in Windows Connect."
                            else "Look for the pairing QR on the device sharing files."
                    }
                }
            } finally {
                runOnUiThread { pairingDecodePending = false }
            }
        }
    }

    private fun decode(buffer: ByteArray, width: Int, height: Int, source: Camera) {
        worker.execute {
            try {
                val result = readQr(buffer, width, height) ?: return@execute
                if (result.startsWith("MOLOSTART:")) {
                    val status = JSONObject(nativeOptical("setup", result))
                    runOnUiThread { if (active && camera === source) startSender(status) }
                } else if (result.startsWith("MOLO1:")) {
                    val status = JSONObject(nativeOptical("frame", result))
                    runOnUiThread { if (active && camera === source) showStatus(status) }
                }
            } finally {
                runOnUiThread { requestFrame(source, width, height) }
            }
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

    private fun showStatus(status: JSONObject) {
        if (finished.get()) return
        if (status.has("error")) {
            message.text = status.getString("error")
            return
        }
        if (!status.has("count")) return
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
        } else if (!status.isNull("repair")) {
            repairButton.visibility = android.view.View.VISIBLE
        }
    }

    private var startRequestedFor: String? = null

    private fun startSender(status: JSONObject) {
        val id = status.optString("setup")
        if (id.isEmpty() || id == startRequestedFor || firstFrameAt != 0L) return
        startRequestedFor = id
        val address = status.optString("repair").takeUnless { it.isBlank() || it == "null" }
        val fallback = "Start code scanned. Tap Start playback on the sender and keep the camera pointed at its screen."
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
            if (!active || !optical || finished.get()) return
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
        init { System.loadLibrary("molo_share") }
        @JvmStatic private external fun nativePairLink(value: String): Boolean
        @JvmStatic private external fun nativeOptical(operation: String, data: String): String
    }
}
