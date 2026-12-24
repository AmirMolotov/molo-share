package app.moloshare

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.media.MediaPlayer
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.SeekBar
import android.widget.TextView
import android.widget.VideoView
import java.util.Locale
import kotlin.math.abs

internal class VideoControls(
    context: Context,
    private val video: VideoView,
    fullscreen: () -> Unit,
    close: () -> Unit,
    private val preview: SeekPreview,
) : FrameLayout(context) {
    private val handler = Handler(Looper.getMainLooper())
    private val tapWindow = ViewConfiguration.getDoubleTapTimeout().toLong()
    private val burst = SeekBurst(tapWindow)
    private val tapSlop = ViewConfiguration.get(context).scaledTouchSlop
    private var player: MediaPlayer? = null
    private var scrubbing = false
    private var resumeAfterScrub = false
    private var scrubOnVideo = false
    private var fallbackQueued = false
    private var previewedPosition: Int? = null
    private var lastSeek = 0L
    private val play = context.playerIcon(R.drawable.glyph_pause, "Pause")
    private val expand = context.playerIcon(R.drawable.glyph_expand, "Fullscreen")
    private val centerControls = LinearLayout(context).apply { gravity = Gravity.CENTER }
    private val cornerControls = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(6), dp(6), dp(6), 0)
    }
    private val closeButton = context.playerIcon(R.drawable.glyph_back, "Back to gallery").apply {
        setOnClickListener { close() }
        visibility = View.GONE
    }
    private var playing = true
    private val time = TextView(context).apply { setTextColor(Color.WHITE); gravity = Gravity.CENTER }
    private val slider = SeekBar(context).apply {
        contentDescription = "Playback position"
        progressTintList = ColorStateList.valueOf(0xccffffff.toInt())
        progressBackgroundTintList = ColorStateList.valueOf(0x45ffffff)
        thumbTintList = ColorStateList.valueOf(0xe6ffffff.toInt())
    }
    private val panel = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER_HORIZONTAL
        setPadding(dp(10), dp(6), dp(10), dp(10))
        setBackgroundColor(0xdf141414.toInt())
    }
    private val previewImage = ImageView(context).apply { scaleType = ImageView.ScaleType.FIT_CENTER }
    private val previewTime = TextView(context).apply {
        setTextColor(Color.WHITE)
        gravity = Gravity.CENTER
        textSize = 14f
    }
    private val previewPanel = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        background = GradientDrawable().apply {
            setColor(0xf2141414.toInt())
            cornerRadius = dp(12).toFloat()
        }
        clipToOutline = true
        addView(previewImage, LinearLayout.LayoutParams(dp(144), dp(81)))
        addView(previewTime, LinearLayout.LayoutParams(-1, dp(26)))
        visibility = View.GONE
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }
    private val feedback = TextView(context).apply {
        background = GradientDrawable().apply {
            setColor(0xe6212121.toInt())
            cornerRadius = dp(18).toFloat()
        }
        setTextColor(Color.WHITE)
        textSize = 17f
        setPadding(dp(13), dp(8), dp(13), dp(8))
        visibility = View.GONE
    }
    private val togglePanel = Runnable {
        if (panel.visibility == View.VISIBLE && video.isPlaying) setChromeVisible(false)
        else show()
    }
    private val hideFeedback = Runnable { feedback.visibility = View.GONE }
    private val seekOnVideo = Runnable {
        fallbackQueued = false
        if (scrubbing) {
            scrubOnVideo = true
            previewImage.visibility = View.GONE
            previewTime.text = stamp(slider.progress)
            player?.seekTo(slider.progress.toLong(), MediaPlayer.SEEK_CLOSEST_SYNC)
        }
    }
    private val hidePanel = Runnable {
        if (!scrubbing && video.isPlaying && !panel.hasFocus() && !centerControls.hasFocus() &&
            !cornerControls.hasFocus()) setChromeVisible(false)
    }
    private val update = object : Runnable {
        override fun run() {
            if (!scrubbing && player != null && panel.visibility == View.VISIBLE) {
                if (SystemClock.uptimeMillis() - lastSeek >= 500L) {
                    slider.progress = video.currentPosition
                    time.text = "${stamp(video.currentPosition)} / ${stamp(video.duration)}"
                }
                updatePlayIcon()
            }
            handler.postDelayed(this, 250L)
        }
    }

    init {
        val touch = View(context).apply {
            contentDescription = "Video controls"
            setOnClickListener { togglePanel.run() }
        }
        var downX = 0f
        var downY = 0f
        var validTap = false
        touch.setOnTouchListener { view, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downX = event.x
                    downY = event.y
                    validTap = true
                }
                MotionEvent.ACTION_MOVE -> if (abs(event.x - downX) > tapSlop || abs(event.y - downY) > tapSlop) {
                    validTap = false
                }
                MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_CANCEL -> validTap = false
                MotionEvent.ACTION_UP -> if (validTap && event.eventTime - event.downTime <= tapWindow) {
                    handleTap(view, event)
                }
            }
            true
        }
        addView(touch, LayoutParams(-1, -1))
        addView(feedback, LayoutParams(-2, -2, Gravity.CENTER_VERTICAL or Gravity.CENTER_HORIZONTAL))
        addView(centerControls, LayoutParams(-2, -2, Gravity.CENTER))
        addView(cornerControls, LayoutParams(-1, -2, Gravity.TOP))
        addView(panel, LayoutParams(-1, -2, Gravity.BOTTOM))
        addView(previewPanel, LayoutParams(dp(144), -2, Gravity.BOTTOM or Gravity.LEFT))
        panel.addView(time)
        panel.addView(slider, LinearLayout.LayoutParams(-1, dp(48)))
        centerControls.addView(context.playerIcon(R.drawable.glyph_seek_back, "Back 10 seconds")
            .apply { setOnClickListener { skip(-10_000) } }, controlsLayout())
        centerControls.addView(play, controlsLayout().apply { width = dp(62); height = dp(56) })
        centerControls.addView(context.playerIcon(R.drawable.glyph_seek_forward, "Forward 10 seconds")
            .apply { setOnClickListener { skip(10_000) } }, controlsLayout())
        cornerControls.addView(closeButton, controlsLayout())
        cornerControls.addView(View(context), LinearLayout.LayoutParams(0, 1, 1f))
        cornerControls.addView(expand, controlsLayout())
        play.setOnClickListener {
            if (video.isPlaying) video.pause() else video.start()
            updatePlayIcon()
            show()
        }
        expand.setOnClickListener { fullscreen(); show() }
        slider.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onStartTrackingTouch(bar: SeekBar) {
                scrubbing = true
                resumeAfterScrub = video.isPlaying
                if (resumeAfterScrub) video.pause()
                scrubOnVideo = false
                previewedPosition = null
                burst.reset()
                handler.removeCallbacksAndMessages(singleTap)
                handler.removeCallbacks(hidePanel)
                handler.removeCallbacks(hideFeedback)
                hideFeedback.run()
                queueVideoPreview(750L)
                showSeekPreview(bar.progress)
            }
            override fun onProgressChanged(bar: SeekBar, progress: Int, fromUser: Boolean) {
                if (!fromUser) return
                time.text = "${stamp(progress)} / ${stamp(video.duration)}"
                if (scrubbing) showSeekPreview(progress) else seek(progress)
            }
            override fun onStopTrackingTouch(bar: SeekBar) {
                scrubbing = false
                cancelVideoPreview()
                preview.cancel()
                previewPanel.visibility = View.GONE
                previewImage.setImageDrawable(null)
                seek(bar.progress)
                if (resumeAfterScrub) video.start()
                show()
            }
        })
        visibility = View.GONE
    }

    fun prepare(media: MediaPlayer) {
        player = media
        slider.max = media.duration.coerceAtLeast(0)
        visibility = View.VISIBLE
        show()
        handler.removeCallbacks(update)
        handler.post(update)
    }

    fun fullscreenChanged(enabled: Boolean) {
        closeButton.visibility = if (enabled) View.VISIBLE else View.GONE
        if (enabled) expand.setIcon(R.drawable.glyph_collapse, "Exit fullscreen")
        else expand.setIcon(R.drawable.glyph_expand, "Fullscreen")
    }

    private fun updatePlayIcon() {
        val nowPlaying = video.isPlaying
        if (playing == nowPlaying) return
        playing = nowPlaying
        if (playing) play.setIcon(R.drawable.glyph_pause, "Pause")
        else play.setIcon(R.drawable.glyph_play, "Play")
    }

    private fun controlsLayout() = LinearLayout.LayoutParams(dp(54), dp(48)).apply {
        marginStart = dp(4)
        marginEnd = dp(4)
    }

    private fun dp(value: Int): Int = context.dp(value)

    private fun handleTap(view: View, event: MotionEvent) {
        handler.removeCallbacksAndMessages(singleTap)
        val direction = if (event.x < view.width / 2f) -1 else 1
        val jump = burst.tap(direction, event.eventTime, playhead(), video.duration)
        if (jump == null) {
            handler.postAtTime({ view.performClick() }, singleTap, event.eventTime + tapWindow)
            return
        }
        applyJump(jump.target, jump.offset, direction)
    }

    private fun applyJump(target: Int, offset: Int, direction: Int) {
        seek(target)
        slider.progress = target
        time.text = "${stamp(target)} / ${stamp(video.duration)}"
        feedback.text = when {
            offset == 0 -> if (direction > 0) "End" else "Start"
            else -> {
                val magnitude = abs(offset)
                val seconds = if (magnitude % 1000 == 0) (magnitude / 1000).toString()
                    else String.format(Locale.getDefault(), "%.1f", magnitude / 1000f)
                val sign = if (offset > 0) "+" else "−"
                "$sign$seconds s"
            }
        }
        (feedback.layoutParams as LayoutParams).apply {
            gravity = Gravity.CENTER_VERTICAL or if (direction > 0) Gravity.END else Gravity.START
            marginStart = dp(20)
            marginEnd = dp(20)
            feedback.layoutParams = this
        }
        feedback.translationY = -dp(50).toFloat()
        feedback.visibility = View.VISIBLE
        feedback.announceForAccessibility(feedback.text)
        handler.removeCallbacks(hideFeedback)
        handler.postDelayed(hideFeedback, 1_100L)
    }

    private fun seek(position: Int) {
        lastSeek = SystemClock.uptimeMillis()
        player?.seekTo(position.toLong(), MediaPlayer.SEEK_CLOSEST)
    }

    private fun playhead(): Int =
        if (SystemClock.uptimeMillis() - lastSeek < 500L) slider.progress else video.currentPosition

    private fun skip(offset: Int) {
        burst.reset()
        handler.removeCallbacksAndMessages(singleTap)
        val start = playhead()
        val target = (start.toLong() + offset).coerceIn(0, slider.max.toLong()).toInt()
        applyJump(target, target - start, if (offset > 0) 1 else -1)
        show()
    }

    private fun queueVideoPreview(delay: Long) {
        if (fallbackQueued) return
        fallbackQueued = true
        handler.postDelayed(seekOnVideo, delay)
    }

    private fun cancelVideoPreview() {
        handler.removeCallbacks(seekOnVideo)
        fallbackQueued = false
    }

    private fun showSeekPreview(position: Int) {
        val width = dp(144)
        val start = panel.paddingLeft + slider.paddingLeft
        val track = slider.width - slider.paddingLeft - slider.paddingRight
        val fraction = position.toFloat() / slider.max.coerceAtLeast(1)
        (previewPanel.layoutParams as LayoutParams).apply {
            bottomMargin = panel.height + dp(8)
            leftMargin = (start + (track * fraction).toInt() - width / 2)
                .coerceIn(0, (this@VideoControls.width - width).coerceAtLeast(0))
            previewPanel.layoutParams = this
        }
        if (previewImage.drawable == null || scrubOnVideo) {
            previewImage.visibility = View.GONE
            previewTime.text = stamp(position)
        }
        previewPanel.visibility = View.VISIBLE
        if (scrubOnVideo) queueVideoPreview(120L)
        val frame = position.coerceAtMost((slider.max - 1).coerceAtLeast(0))
        preview.request(frame) { bitmap ->
            if (bitmap != null) {
                cancelVideoPreview()
                scrubOnVideo = false
                previewedPosition = position
                previewImage.setImageBitmap(bitmap)
                previewImage.visibility = View.VISIBLE
                previewTime.text = stamp(position)
            } else if (previewedPosition != position && !scrubOnVideo) {
                cancelVideoPreview()
                seekOnVideo.run()
            }
        }
    }

    private fun setChromeVisible(visible: Boolean) {
        val mode = if (visible) View.VISIBLE else View.GONE
        panel.visibility = mode
        centerControls.visibility = mode
        cornerControls.visibility = mode
    }

    private fun show() {
        setChromeVisible(true)
        handler.removeCallbacks(hidePanel)
        handler.postDelayed(hidePanel, 3500L)
    }

    override fun onDetachedFromWindow() {
        handler.removeCallbacksAndMessages(null)
        preview.close()
        super.onDetachedFromWindow()
    }

    private companion object {
        val singleTap = Any()
        fun stamp(ms: Int): String {
            val seconds = ms.coerceAtLeast(0) / 1000
            return if (seconds >= 3600) String.format(Locale.ROOT, "%d:%02d:%02d", seconds / 3600, seconds / 60 % 60, seconds % 60)
                else String.format(Locale.ROOT, "%d:%02d", seconds / 60, seconds % 60)
        }
    }
}
