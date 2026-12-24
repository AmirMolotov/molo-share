package app.moloshare

import android.app.Activity
import android.content.pm.ActivityInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.VideoView
import java.io.File
import java.net.URL

class PlayerActivity : Activity() {
    private lateinit var video: VideoView
    private lateinit var controls: VideoControls
    private lateinit var bar: LinearLayout
    private lateinit var layout: LinearLayout
    private var position = 0
    private var prepared = false
    private var resumePlayback = true
    private var fullscreen = false
    private var videoOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
    private var windowOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
    private var boundNetwork: Network? = null
    private var previousNetwork: Network? = null
    private var photoPager: PhotoPager? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        setTheme(Appearance.theme(this))
        super.onCreate(savedInstanceState)
        val imageMode = intent.getBooleanExtra("image", false)
        if (imageMode) Appearance.applyBars(this)
        else Appearance.applyBars(this, darkOverride = true, colorOverride = VIDEO_SURFACE)
        position = savedInstanceState?.getInt("position") ?: 0
        resumePlayback = savedInstanceState?.getBoolean("playing") ?: true
        fullscreen = savedInstanceState?.getBoolean("fullscreen") ?: false
        windowOrientation = savedInstanceState?.getInt("windowOrientation") ?: requestedOrientation
        videoOrientation = savedInstanceState?.getInt("videoOrientation") ?: ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        val url = intent.getStringExtra("url")
        val local = intent.getStringExtra("local")
        val document = intent.data
        if (url == null && local == null && document == null) return finish()
        val name = intent.getStringExtra("name") ?: "Video"
        val title = TextView(this).apply {
            text = name
            textSize = 19f
            maxLines = 2
            setTextColor(if (imageMode) Appearance.foreground(this@PlayerActivity) else 0xdfffffff.toInt())
            gravity = Gravity.CENTER_VERTICAL
        }
        val close = (if (imageMode) iconControl(R.drawable.glyph_back, "Back to gallery")
            else playerIcon(R.drawable.glyph_back, "Back to gallery")).apply {
            setOnClickListener { finish() }
        }
        bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(dp(10), dp(6), dp(16), dp(6))
            setBackgroundColor(if (imageMode) Appearance.canvas(this@PlayerActivity) else VIDEO_SURFACE)
            addView(close, LinearLayout.LayoutParams(dp(48), dp(48)))
            addView(title, LinearLayout.LayoutParams(0, -1, 1f).apply { marginStart = dp(8) })
        }
        val message = TextView(this).apply {
            text = if (imageMode) "Opening image…" else "Opening video…"
            textSize = 16f
            setTextColor(android.graphics.Color.WHITE)
            gravity = Gravity.CENTER
        }
        val frame = FrameLayout(this).apply {
            setBackgroundColor(VIDEO_SURFACE)
        }
        layout = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(if (imageMode) Appearance.canvas(this@PlayerActivity) else VIDEO_SURFACE)
            addView(bar, LinearLayout.LayoutParams(-1, -2))
            addView(frame, LinearLayout.LayoutParams(-1, 0, 1f))
            if (Build.VERSION.SDK_INT >= 30) {
                setOnApplyWindowInsetsListener { view, insets ->
                    val types = WindowInsets.Type.displayCutout() or if (fullscreen) 0 else WindowInsets.Type.systemBars()
                    val safe = insets.getInsets(types)
                    view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
                    insets
                }
            }
        }
        if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false)
        setContentView(layout)
        if (imageMode) {
            val selectedUrl = savedInstanceState?.getString("photoUrl") ?: url
            val selectedName = savedInstanceState?.getString("photoName") ?: name
            val gallery = PhotoSessions.get(intent.getStringExtra("photoSession"))
            val photos = gallery ?: listOf(PhotoSource(selectedName, selectedUrl, local, document))
            val first = photos.indexOfFirst { it.url == selectedUrl }.coerceAtLeast(0)
            photoPager = PhotoPager(this, photos, first, ::loadImage) { photo, failed ->
                title.text = photo.name
                if (failed) photo.uri?.let { openInSystem(it, photo.name) }
            }
            frame.addView(photoPager, FrameLayout.LayoutParams(-1, -1))
            return
        }
        video = VideoView(this)
        frame.addView(video, FrameLayout.LayoutParams(-1, -1, Gravity.CENTER))
        frame.addView(message, FrameLayout.LayoutParams(-1, -1))
        val preview = SeekPreview(
            remote = url?.let { endpoint -> { at -> remoteVideoFrame(endpoint, at.toLong()) } },
            open = { VideoFrames(this, url, local?.let(::File), intent.getLongExtra("bytes", -1L), document) },
        )
        controls = VideoControls(this, video, { setFullscreen(!fullscreen) }, ::finish, preview)
        frame.addView(controls, FrameLayout.LayoutParams(-1, -1))
        setFullscreen(fullscreen)
        video.setOnPreparedListener { player ->
            prepared = true
            val width = player.videoWidth
            val height = player.videoHeight
            if (width > 0 && height > 0) {
                videoOrientation = when {
                    width > height -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                    height > width -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
                    else -> windowOrientation
                }
                if (fullscreen) setFullscreen(true)
            }
            message.visibility = android.view.View.GONE
            if (position > 0) video.seekTo(position)
            if (resumePlayback) video.start()
            controls.prepare(player)
        }
        video.setOnErrorListener { _, _, _ ->
            prepared = false
            if (document != null && openInSystem(document, name)) return@setOnErrorListener true
            controls.visibility = View.GONE
            message.visibility = android.view.View.VISIBLE
            message.text = if (url != null) "This video could not play. Check the Wi-Fi connection and file format."
                else "This video could not open. Check that the file is available and the format is supported."
            true
        }
        if (url != null) {
            val manager = getSystemService(ConnectivityManager::class.java)
            routeToPeer(this, URL(url))?.let { network ->
                previousNetwork = manager?.boundNetworkForProcess
                if (manager?.bindProcessToNetwork(network) == true) boundNetwork = network
            }
        }
        video.setVideoURI(document ?: if (url != null) Uri.parse(url) else Uri.fromFile(File(local!!)))
    }

    @Suppress("DEPRECATION")
    private fun setFullscreen(enabled: Boolean) {
        fullscreen = enabled
        bar.visibility = if (enabled) View.GONE else View.VISIBLE
        layout.setBackgroundColor(if (enabled) Color.BLACK else VIDEO_SURFACE)
        controls.fullscreenChanged(enabled)
        val orientation = if (enabled && videoOrientation != ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED) {
            videoOrientation
        } else windowOrientation
        if (requestedOrientation != orientation) requestedOrientation = orientation
        if (Build.VERSION.SDK_INT >= 30) {
            window.decorView.windowInsetsController?.let { controller ->
                controller.systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                if (enabled) controller.hide(WindowInsets.Type.systemBars())
                else controller.show(WindowInsets.Type.systemBars())
            }
            layout.requestApplyInsets()
        } else {
            window.decorView.systemUiVisibility = if (enabled) {
                View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or View.SYSTEM_UI_FLAG_FULLSCREEN or
                    View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or
                    View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
            } else 0
        }
        if (!enabled) Appearance.applyBars(this, darkOverride = true, colorOverride = VIDEO_SURFACE)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && fullscreen && ::controls.isInitialized) setFullscreen(true)
    }

    private fun loadImage(photo: PhotoSource) = runCatching {
        photo.uri?.let { return@runCatching decodeImage(contentResolver, it, 2048) }
        val url = photo.url
        val temporary = if (url != null) File.createTempFile("molo-preview-", ".image", cacheDir) else null
        try {
            if (url != null && temporary != null) {
                useHttp(url, retryReadConnection = true) { connection ->
                    connection.checkStatus()
                    connection.inputStream.use { input -> temporary.outputStream().use { input.copyTo(it) } }
                }
            }
            decodeImage(temporary ?: File(requireNotNull(photo.local)), 2048)
        } finally {
            temporary?.delete()
        }
    }.getOrNull()

    private fun openInSystem(uri: Uri, name: String): Boolean {
        if (isFinishing || isDestroyed) return false
        return runCatching {
            startActivity(systemFileIntent(uri, name, fileMimeType(this, uri, name)))
            finish()
        }.isSuccess
    }

    override fun onPause() {
        if (::video.isInitialized && prepared) {
            position = video.currentPosition
            resumePlayback = video.isPlaying
            video.pause()
        }
        super.onPause()
    }

    override fun onResume() {
        super.onResume()
        if (::video.isInitialized && prepared && resumePlayback) video.start()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putInt("position", if (::video.isInitialized && prepared) video.currentPosition else position)
        outState.putBoolean("playing", resumePlayback)
        outState.putBoolean("fullscreen", fullscreen)
        outState.putInt("windowOrientation", windowOrientation)
        outState.putInt("videoOrientation", videoOrientation)
        photoPager?.current?.let {
            outState.putString("photoUrl", it.url)
            outState.putString("photoName", it.name)
        }
    }

    override fun onDestroy() {
        photoPager?.close()
        if (::video.isInitialized) video.stopPlayback()
        val manager = getSystemService(ConnectivityManager::class.java)
        if (boundNetwork != null && manager?.boundNetworkForProcess == boundNetwork) {
            manager?.bindProcessToNetwork(previousNetwork)
        }
        super.onDestroy()
    }

    private companion object {
        const val VIDEO_SURFACE = 0xff0d0d0d.toInt()
    }
}

internal fun android.content.Context.dp(value: Int): Int = (value * resources.displayMetrics.density + 0.5f).toInt()
