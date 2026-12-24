package app.moloshare

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import org.json.JSONObject
import kotlin.math.hypot

internal class RemoteDisplayView(
    context: Context,
    private val send: (JSONObject) -> Unit,
    private val zoomChanged: (Float) -> Unit,
) : View(context) {
    private val bounds = RectF()
    private val imagePaint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val cursorPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE; strokeWidth = dp(2).toFloat() }
    private var image: Bitmap? = null
    private var last: Point? = null
    private var down: Point? = null
    private var downX = 0f
    private var downY = 0f
    private var dragging = false
    private enum class Gesture { SINGLE, PENDING, SCROLL, VIEWPORT }
    private var gesture = Gesture.SINGLE
    private var previousFocus = Point(0f, 0f)
    private var previousSpan = 0f
    private var zoom = 1f
    private var offsetX = 0f
    private var offsetY = 0f
    private var wheel = 0f
    private var rightGesture = false
    private var penDown = false
    private var lastRight = -200L
    private val slop = ViewConfiguration.get(context).scaledTouchSlop
    private val longClick = Runnable {
        if (!dragging && gesture == Gesture.SINGLE && !rightGesture) {
            down?.let { point -> rightGesture = true; rightClick(point) }
        }
    }

    private data class Point(val x: Float, val y: Float)

    init {
        contentDescription = "Windows display. Pinch to zoom. Touch or use the S Pen to control Windows."
        isClickable = true
    }

    fun show(frame: Bitmap?) {
        image = frame
        if (frame == null) {
            if (dragging) last?.let { sendAt("up", it) }
            removeCallbacks(longClick)
            dragging = false
            gesture = Gesture.SINGLE
            down = null
            last = null
        }
        fitImage()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) = fitImage()

    private fun dp(value: Int): Int = context.dp(value)

    private fun fitImage() {
        val frame = image
        if (frame == null) bounds.setEmpty() else {
            val scale = minOf(width.toFloat() / frame.width, height.toFloat() / frame.height)
            val w = frame.width * scale * zoom
            val h = frame.height * scale * zoom
            val maxX = ((w - width) / 2).coerceAtLeast(0f)
            val maxY = ((h - height) / 2).coerceAtLeast(0f)
            offsetX = offsetX.coerceIn(-maxX, maxX)
            offsetY = offsetY.coerceIn(-maxY, maxY)
            bounds.set((width - w) / 2 + offsetX, (height - h) / 2 + offsetY,
                (width + w) / 2 + offsetX, (height + h) / 2 + offsetY)
        }
        invalidate()
    }

    fun setZoom(value: Float) {
        val center = Point(width / 2f, height / 2f)
        zoomAt(value, center, center)
    }

    private fun zoomAt(value: Float, from: Point, to: Point) {
        if (bounds.isEmpty) return
        val x = (from.x - bounds.left) / bounds.width()
        val y = (from.y - bounds.top) / bounds.height()
        val next = value.coerceIn(1f, 4f)
        val changed = next != zoom
        zoom = next
        fitImage()
        offsetX += to.x - bounds.left - x * bounds.width()
        offsetY += to.y - bounds.top - y * bounds.height()
        fitImage()
        if (changed) zoomChanged(zoom)
    }

    private fun center(event: MotionEvent) = Point(
        (event.getX(0) + event.getX(1)) / 2,
        (event.getY(0) + event.getY(1)) / 2,
    )

    private fun span(event: MotionEvent) =
        hypot(event.getX(0) - event.getX(1), event.getY(0) - event.getY(1)).coerceAtLeast(1f)

    private fun moveTwoFingers(event: MotionEvent, point: Point) {
        val focus = center(event)
        val distance = span(event)
        val dy = focus.y - previousFocus.y
        if (gesture == Gesture.PENDING) {
            gesture = when {
                zoom > 1f || kotlin.math.abs(distance - previousSpan) > slop -> Gesture.VIEWPORT
                kotlin.math.abs(dy) > slop -> Gesture.SCROLL
                else -> return
            }
        }
        if (gesture == Gesture.VIEWPORT) {
            zoomAt(zoom * distance / previousSpan, previousFocus, focus)
        } else {
            wheel += dy
            val steps = (wheel / dp(25)).toInt()
            if (steps != 0) {
                wheel -= steps * dp(25)
                sendAt("wheel", down ?: point, steps)
            }
        }
        previousFocus = focus
        previousSpan = distance
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        image?.let { canvas.drawBitmap(it, null, bounds, imagePaint) }
        last?.let {
            val x = bounds.left + it.x * bounds.width()
            val y = bounds.top + it.y * bounds.height()
            cursorPaint.color = Color.BLACK
            canvas.drawCircle(x, y, dp(6).toFloat(), cursorPaint)
            cursorPaint.color = Color.WHITE
            canvas.drawCircle(x, y, dp(4).toFloat(), cursorPaint)
        }
    }

    private fun hit(event: MotionEvent, clamp: Boolean = false): Point? {
        if (bounds.isEmpty || !clamp && !bounds.contains(event.x, event.y)) return null
        return Point(((event.x - bounds.left) / bounds.width()).coerceIn(0f, 1f),
            ((event.y - bounds.top) / bounds.height()).coerceIn(0f, 1f))
    }

    private fun sendAt(kind: String, point: Point, steps: Int? = null) {
        last = point
        invalidate()
        send(JSONObject().put("type", kind).put("x", point.x.toDouble()).put("y", point.y.toDouble()).apply {
            if (steps != null) put("steps", steps)
        })
    }

    private fun rightClick(point: Point) {
        val elapsed = SystemClock.uptimeMillis()
        if (elapsed - lastRight < 160) return
        lastRight = elapsed
        sendAt("right", point)
    }

    fun penRightClick() { last?.let(::rightClick) }

    private fun barrel(event: MotionEvent, point: Point) {
        val mask = MotionEvent.BUTTON_STYLUS_PRIMARY or MotionEvent.BUTTON_STYLUS_SECONDARY or MotionEvent.BUTTON_SECONDARY
        val pressed = event.buttonState and mask != 0 ||
            (event.actionMasked == MotionEvent.ACTION_BUTTON_PRESS && event.actionButton and mask != 0)
        if (pressed && !penDown) {
            if (dragging) sendAt("up", point)
            dragging = false
            rightGesture = true
            removeCallbacks(longClick)
            rightClick(point)
        }
        penDown = pressed
    }

    override fun onHoverEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_HOVER_EXIT) { penDown = false; return true }
        val point = hit(event) ?: return super.onHoverEvent(event)
        barrel(event, point)
        sendAt("move", point)
        return true
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        val point = hit(event) ?: return super.onGenericMotionEvent(event)
        return when (event.actionMasked) {
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> {
                barrel(event, point)
                true
            }
            MotionEvent.ACTION_SCROLL -> {
                val steps = event.getAxisValue(MotionEvent.AXIS_VSCROLL).toInt()
                if (steps != 0) sendAt("wheel", point, steps)
                true
            }
            else -> super.onGenericMotionEvent(event)
        }
    }

    override fun performClick(): Boolean {
        super.performClick()
        return true
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val point = hit(event, clamp = true) ?: return false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                down = hit(event)
                downX = event.x
                downY = event.y
                dragging = false
                gesture = Gesture.SINGLE
                rightGesture = penDown
                wheel = 0f
                if (down != null) {
                    barrel(event, point)
                    sendAt("move", point)
                    if (!rightGesture) postDelayed(longClick, ViewConfiguration.getLongPressTimeout().toLong())
                }
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                removeCallbacks(longClick)
                if (dragging) sendAt("up", point)
                dragging = false
                gesture = Gesture.PENDING
                previousFocus = center(event)
                previousSpan = span(event)
            }
            MotionEvent.ACTION_MOVE -> {
                barrel(event, point)
                if (gesture != Gesture.SINGLE && event.pointerCount >= 2) {
                    moveTwoFingers(event, point)
                } else if (gesture == Gesture.SINGLE && down != null && !rightGesture) {
                    if (!dragging && hypot(event.x - downX, event.y - downY) > slop) {
                        removeCallbacks(longClick)
                        sendAt("down", down ?: point)
                        dragging = true
                    }
                    if (dragging) sendAt("move", point)
                }
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                removeCallbacks(longClick)
                if (dragging) sendAt("up", point)
                else if (gesture == Gesture.SINGLE && down != null && !rightGesture && event.actionMasked == MotionEvent.ACTION_UP) {
                    performClick()
                    sendAt("left", point)
                }
                dragging = false
                down = null
            }
        }
        return true
    }
}
