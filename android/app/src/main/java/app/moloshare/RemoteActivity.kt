package app.moloshare

import android.app.Activity
import android.content.pm.ActivityInfo
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.os.Bundle
import android.text.InputType
import android.text.TextUtils
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.TextView
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.roundToInt

class RemoteActivity : Activity() {
    private lateinit var screen: RemoteDisplayView
    private lateinit var displaysButton: Button
    private lateinit var zoomButton: Button
    private lateinit var qualityButton: ImageButton
    private lateinit var message: TextView
    private lateinit var copyDiagnostics: Button
    private lateinit var diagnostics: RemoteDiagnostics
    private lateinit var keyboardPanel: LinearLayout
    private lateinit var editor: EditText
    private var connection: RemoteConnection? = null
    private var displays = emptyList<RemoteDisplay>()
    private var selected: String? = null
    private var requestedDisplay: String? = null
    private var lastOrientation: Int? = null
    private var quality = RemoteQuality.BALANCED
    private val pendingFrame = AtomicReference<RemoteFrame>()
    private val rendering = AtomicBoolean()

    override fun onCreate(savedInstanceState: Bundle?) {
        setTheme(R.style.MoloRemoteTheme)
        super.onCreate(savedInstanceState)
        val pairing = intent.getStringExtra("remote")?.let(RemotePairing::parse) ?: return finish()
        diagnostics = RemoteDiagnostics(this, savedInstanceState != null)
        diagnostics.record("Remote Control opened (recreated: ${savedInstanceState != null})")
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON or WindowManager.LayoutParams.FLAG_SECURE)
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
        screen = RemoteDisplayView(this, { connection?.send(it) }) { zoom ->
            zoomButton.text = zoomLabel(zoom)
        }
        displaysButton = chromeButton("Displays").apply {
            gravity = Gravity.CENTER_VERTICAL or Gravity.START
            ellipsize = TextUtils.TruncateAt.END
            setSingleLine()
            isEnabled = false
            setOnClickListener { chooseDisplay() }
        }
        zoomButton = chromeButton("Fit").apply {
            contentDescription = "Zoom options"
            isEnabled = false
            setOnClickListener { chooseZoom() }
        }
        qualityButton = playerIcon(R.drawable.glyph_quality, "Stream quality").apply {
            isEnabled = false
            setOnClickListener { chooseQuality() }
        }
        message = TextView(this).apply {
            text = "Connecting to Windows…"
            textSize = 14f
            gravity = Gravity.CENTER
            setTextColor(Color.WHITE)
            setBackgroundColor(SURFACE)
            setPadding(dp(12), dp(8), dp(12), dp(8))
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        copyDiagnostics = chromeButton("Copy diagnostics", CHIP).apply {
            visibility = View.GONE
            setOnClickListener { RemoteDiagnostics.copyLast(this@RemoteActivity) }
        }
        val bar = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(4), 0, dp(4), 0)
            addView(playerIcon(R.drawable.glyph_back, "Disconnect Remote Control").apply {
                setOnClickListener { finish() }
            }, toolbarSize())
            addView(displaysButton, LinearLayout.LayoutParams(0, dp(48), 1f))
            addView(zoomButton, LinearLayout.LayoutParams(dp(62), dp(48)))
            addView(qualityButton, toolbarSize())
            addView(playerIcon(R.drawable.glyph_keyboard, "Android on-screen keyboard").apply {
                setOnClickListener { toggleKeyboard() }
            }, toolbarSize())
        }
        val stage = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            addView(screen, FrameLayout.LayoutParams(-1, -1))
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                gravity = Gravity.CENTER_HORIZONTAL
                addView(message, LinearLayout.LayoutParams(-1, -2))
                addView(copyDiagnostics, LinearLayout.LayoutParams(-2, -2))
            }, FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM))
        }
        keyboardPanel = buildKeyboard()
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(SURFACE)
            addView(bar, LinearLayout.LayoutParams(-1, -2))
            addView(stage, LinearLayout.LayoutParams(-1, 0, 1f))
            addView(keyboardPanel, LinearLayout.LayoutParams(-1, -2))
            if (Build.VERSION.SDK_INT >= 30) {
                window.setDecorFitsSystemWindows(false)
                setOnApplyWindowInsetsListener { view, insets ->
                    val safe = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
                    view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
                    insets
                }
            }
        })
        Appearance.applyBars(this, darkOverride = true, colorOverride = SURFACE)
        if (savedInstanceState != null) {
            showDisconnected("Android restarted Remote Control. Copy the diagnostics or scan a new QR.")
            return
        }
        connection = RemoteConnection(this, pairing, diagnostics, ::queueFrame, ::showReconnecting) { reason ->
            runOnUiThread {
                if (!isFinishing && !isDestroyed && connection != null) {
                    connection?.close()
                    connection = null
                    showDisconnected(reason)
                }
            }
        }.also { it.start() }
    }

    private fun toolbarSize() = LinearLayout.LayoutParams(dp(48), dp(48))

    private fun chromeButton(title: String, fill: Int = Color.TRANSPARENT): Button = Button(this).apply {
        text = title
        isAllCaps = false
        textSize = 14f
        setTextColor(ColorStateList(
            arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()),
            intArrayOf(0xff9a9ea4.toInt(), 0xffeceef1.toInt()),
        ))
        stateListAnimator = null
        minWidth = 0
        minimumWidth = 0
        minHeight = dp(48)
        setPadding(dp(10), 0, dp(10), 0)
        background = RippleDrawable(
            ColorStateList.valueOf(0x24ffffff),
            GradientDrawable().apply { cornerRadius = dp(10).toFloat(); setColor(fill) },
            GradientDrawable().apply { cornerRadius = dp(10).toFloat(); setColor(Color.WHITE) },
        )
    }

    private fun zoomLabel(zoom: Float) = if (zoom == 1f) "Fit" else "${(zoom * 100).roundToInt()}%"

    private fun chooseZoom() {
        PopupMenu(this, zoomButton).apply {
            listOf("Fit to screen", "200%", "300%", "400%").forEachIndexed { index, title ->
                menu.add(0, index + 1, index, title)
            }
            setOnMenuItemClickListener { item -> screen.setZoom(item.itemId.toFloat()); true }
            show()
        }
    }

    private fun chooseQuality() {
        PopupMenu(this, qualityButton).apply {
            RemoteQuality.entries.forEach { option ->
                menu.add(1, option.ordinal + 1, option.ordinal, option.title)
            }
            menu.setGroupCheckable(1, true, true)
            menu.findItem(quality.ordinal + 1).isChecked = true
            setOnMenuItemClickListener { item ->
                quality = RemoteQuality.entries[item.itemId - 1]
                connection?.setQuality(quality)
                qualityButton.contentDescription = "Stream quality, " + quality.title
                true
            }
            show()
        }
    }

    private fun showReconnecting() {
        runOnUiThread {
            if (isFinishing || isDestroyed || connection == null) return@runOnUiThread
            screen.show(null)
            displaysButton.isEnabled = false
            zoomButton.isEnabled = false
            qualityButton.isEnabled = false
            message.text = "Reconnecting to Windows…"
            message.visibility = View.VISIBLE
        }
    }

    private fun queueFrame(frame: RemoteFrame) {
        pendingFrame.getAndSet(frame)?.image?.recycle()
        if (rendering.compareAndSet(false, true)) runOnUiThread(::renderPending)
    }

    private fun renderPending() {
        val frame = pendingFrame.getAndSet(null)
        if (frame != null) {
            val switching = requestedDisplay?.let { wanted ->
                wanted != frame.selected && frame.displays.any { it.id == wanted }
            } == true
            if (isFinishing || isDestroyed || connection == null || switching) frame.image?.recycle()
            else try {
                showFrame(frame)
            } catch (error: RuntimeException) {
                diagnostics.record("Android could not display the remote screen", error)
                connection?.close()
                connection = null
                showDisconnected("Android could not display the Windows screen.")
            }
        }
        rendering.set(false)
        if (pendingFrame.get() != null && rendering.compareAndSet(false, true)) screen.post(::renderPending)
    }

    private fun showFrame(frame: RemoteFrame) {
        val info = frame.displays.firstOrNull { it.id == frame.selected }
        displays = frame.displays
        requestedDisplay = null
        if (info != null) {
            if (selected != null && selected != info.id) connection?.select(info.id)
            selected = info.id
            val label = info.name
            if (displaysButton.text != label) displaysButton.text = label
            displaysButton.isEnabled = true
            val orientation = when {
                info.width > info.height -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                info.height > info.width -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
                else -> ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
            }
            if (lastOrientation != orientation) {
                lastOrientation = orientation
                diagnostics.record("Display size ${info.width} × ${info.height}; requested orientation $orientation")
                if (requestedOrientation != orientation) {
                    try {
                        requestedOrientation = orientation
                    } catch (error: RuntimeException) {
                        diagnostics.record("Android could not change orientation; keeping the current layout", error)
                    }
                }
            }
        } else {
            displaysButton.isEnabled = false
        }
        zoomButton.isEnabled = frame.image != null
        qualityButton.isEnabled = info != null && frame.frameModes
        val warning = when {
            frame.image == null -> "Windows display unavailable."
            frame.inputUnavailable -> "Windows blocked that input. Switch to a regular desktop window."
            else -> null
        }
        if (warning == null) message.visibility = View.GONE else {
            if (message.text != warning) message.text = warning
            message.visibility = View.VISIBLE
        }
        screen.show(frame.image)
        if (frame.image != null) connection?.shown(frame.selected) else connection?.hidden()
    }

    private fun chooseDisplay() {
        val options = displays
        PopupMenu(this, displaysButton).apply {
            for ((index, display) in options.withIndex()) {
                val orientation = if (display.width > display.height) "landscape" else if (display.height > display.width) "portrait" else "square"
                val primary = if (display.primary) " · Primary" else ""
                menu.add(0, index + 1, index, display.name + " · " + orientation + primary).apply {
                    isCheckable = true
                    isChecked = display.id == selected
                }
            }
            setOnMenuItemClickListener { item ->
                val display = options.getOrNull(item.itemId - 1) ?: return@setOnMenuItemClickListener false
                if (display.id != selected) {
                    requestedDisplay = display.id
                    screen.setZoom(1f)
                    screen.show(null)
                    connection?.select(display.id)
                    message.text = "Switching to " + display.name + "…"
                    message.visibility = View.VISIBLE
                }
                true
            }
            show()
        }
    }

    private fun buildKeyboard(): LinearLayout {
        editor = EditText(this).apply {
            hint = "Type or write with S Pen"
            contentDescription = "Text to send to Windows"
            maxLines = 3
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE
            imeOptions = EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_SEND
            setOnEditorActionListener { _, action, _ ->
                if (action != EditorInfo.IME_ACTION_SEND) false else {
                    sendText()
                    true
                }
            }
        }
        val keys = chromeButton("Keys").apply {
            contentDescription = "Windows navigation keys"
            setOnClickListener { chooseKey(this) }
        }
        val send = playerIcon(R.drawable.glyph_send, "Send text to Windows").apply {
            setOnClickListener { sendText() }
        }
        return LinearLayout(this).apply {
            visibility = View.GONE
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(4), dp(4), dp(4), dp(4))
            addView(keys, LinearLayout.LayoutParams(-2, dp(48)))
            addView(editor, LinearLayout.LayoutParams(0, -2, 1f))
            addView(send, toolbarSize())
        }
    }

    private fun chooseKey(anchor: View) {
        val keys = listOf("Enter" to "enter", "Backspace" to "backspace", "Tab" to "tab",
            "Escape" to "escape", "Delete" to "delete", "Left arrow" to "left",
            "Up arrow" to "up", "Down arrow" to "down", "Right arrow" to "right")
        PopupMenu(this, anchor).apply {
            keys.forEachIndexed { index, (label, _) -> menu.add(0, index + 1, index, label) }
            setOnMenuItemClickListener { item ->
                connection?.send(JSONObject().put("type", "key").put("value", keys[item.itemId - 1].second))
                true
            }
            show()
        }
    }

    private fun sendText() {
        val host = connection ?: return
        val value = editor.text.toString()
        var start = 0
        while (start < value.length) {
            var end = minOf(start + 256, value.length)
            if (end < value.length && value[end - 1].isHighSurrogate()) end--
            host.send(JSONObject().put("type", "text").put("value", value.substring(start, end)))
            start = end
        }
        editor.text.clear()
    }

    private fun toggleKeyboard() {
        if (keyboardPanel.visibility == View.VISIBLE) collapseKeyboard()
        else if (connection != null && selected != null) {
            keyboardPanel.visibility = View.VISIBLE
            editor.requestFocus()
            editor.post { getSystemService(InputMethodManager::class.java)?.showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT) }
        }
    }

    private fun collapseKeyboard() {
        getSystemService(InputMethodManager::class.java)?.hideSoftInputFromWindow(editor.windowToken, 0)
        editor.clearFocus()
        keyboardPanel.visibility = View.GONE
    }

    private fun showDisconnected(reason: String) {
        screen.show(null)
        message.text = reason
        message.visibility = View.VISIBLE
        copyDiagnostics.visibility = View.VISIBLE
        displaysButton.isEnabled = false
        zoomButton.isEnabled = false
        qualityButton.isEnabled = false
        collapseKeyboard()
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.keyCode == KeyEvent.KEYCODE_STYLUS_BUTTON_PRIMARY && ::screen.isInitialized) {
            if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) screen.penRightClick()
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    override fun onStop() {
        if (connection != null) {
            diagnostics.record("Android stopped the activity (finishing: $isFinishing, configuration change: $isChangingConfigurations)")
        }
        connection?.close()
        connection = null
        if (!isFinishing && ::message.isInitialized) showDisconnected("Session ended. Scan a new QR to reconnect.")
        super.onStop()
    }

    override fun onDestroy() {
        pendingFrame.getAndSet(null)?.image?.recycle()
        if (::screen.isInitialized) screen.show(null)
        super.onDestroy()
    }

    private companion object {
        const val SURFACE = 0xff181a1d.toInt()
        const val CHIP = 0xff303338.toInt()
    }
}
