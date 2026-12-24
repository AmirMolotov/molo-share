package app.moloshare

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Color
import android.net.Uri
import android.util.LruCache
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.VelocityTracker
import android.view.ViewConfiguration
import android.view.animation.DecelerateInterpolator
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.TextView
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.Future
import kotlin.math.abs

internal data class PhotoSource(val name: String, val url: String? = null, val local: String? = null, val uri: Uri? = null)

internal object PhotoSessions {
    private val sessions = LruCache<String, List<PhotoSource>>(4)

    fun store(photos: List<PhotoSource>): String = UUID.randomUUID().toString().also { sessions.put(it, photos) }

    fun get(id: String?): List<PhotoSource>? = id?.let(sessions::get)
}

internal class PhotoPager(
    context: Context,
    private val photos: List<PhotoSource>,
    first: Int,
    private val load: (PhotoSource) -> Bitmap?,
    private val selected: (PhotoSource, Boolean) -> Unit,
) : FrameLayout(context) {
    private class Page(val container: FrameLayout, val image: ImageView, val message: TextView) {
        var task: Future<*>? = null
        var failed = false
    }

    private val worker = Executors.newFixedThreadPool(2)
    private val pages = mutableMapOf<Int, Page>()
    private val configuration = ViewConfiguration.get(context)
    private var index = first
    val current: PhotoSource get() = photos[index]
    private var offset = 0f
    private var zoom = 1f
    private var panX = 0f
    private var panY = 0f
    private var downX = 0f
    private var downY = 0f
    private var lastX = 0f
    private var lastY = 0f
    private var startOffset = 0f
    private var dragging = false
    private var multiTouch = false
    private var velocity: VelocityTracker? = null
    private var settle: ValueAnimator? = null
    private val scale = ScaleGestureDetector(context, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
        override fun onScale(detector: ScaleGestureDetector): Boolean {
            zoomAt(zoom * detector.scaleFactor, detector.focusX, detector.focusY)
            return true
        }
    }).apply { isQuickScaleEnabled = false }
    private val taps = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(event: MotionEvent) = true
        override fun onDoubleTap(event: MotionEvent): Boolean {
            if (offset == 0f) zoomAt(if (zoom > 1f) 1f else 2.5f, event.x, event.y)
            return true
        }
    })

    init {
        clipChildren = true
        showNeighbors()
    }

    private fun showNeighbors() {
        val wanted = (index - 1..index + 1).filter { it in photos.indices }
        for (old in pages.keys.toList() - wanted.toSet()) {
            val page = pages.remove(old) ?: continue
            page.task?.cancel(true)
            removeView(page.container)
        }
        for (number in listOf(index, index + 1, index - 1).filter { it in wanted }) {
            if (pages.containsKey(number)) continue
            val photo = photos[number]
            val image = ImageView(context).apply {
                scaleType = ImageView.ScaleType.FIT_CENTER
                contentDescription = photo.name
            }
            val message = TextView(context).apply {
                gravity = Gravity.CENTER
                setTextColor(Color.WHITE)
                text = "Opening image…"
            }
            val container = FrameLayout(context).apply {
                addView(image, LayoutParams(-1, -1))
                addView(message, LayoutParams(-1, -1))
            }
            val page = Page(container, image, message)
            pages[number] = page
            addView(container, LayoutParams(-1, -1))
            page.task = worker.submit {
                val bitmap = load(photo)
                post {
                    if (pages[number] !== page) {
                        bitmap?.recycle()
                    } else if (bitmap == null) {
                        page.failed = true
                        page.message.text = "This image could not open."
                        if (number == index) selected(photo, true)
                    } else {
                        image.setImageBitmap(bitmap)
                        message.visibility = GONE
                    }
                }
            }
        }
        movePages(0f)
        selected(current, pages[index]?.failed == true)
    }

    private fun movePages(value: Float) {
        offset = value
        for ((number, page) in pages) {
            page.container.translationX = (number - index) * width + offset
            page.container.importantForAccessibility = if (number == index) IMPORTANT_FOR_ACCESSIBILITY_AUTO
                else IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        }
    }

    private fun zoomAt(requested: Float, x: Float, y: Float) {
        val next = requested.coerceIn(1f, 5f)
        val focusX = x - width / 2f
        val focusY = y - height / 2f
        panX = focusX - (focusX - panX) * next / zoom
        panY = focusY - (focusY - panY) * next / zoom
        zoom = next
        applyZoom()
    }

    private fun applyZoom() {
        val image = pages[index]?.image ?: return
        val drawable = image.drawable ?: return
        if (width <= 0 || height <= 0 || drawable.intrinsicWidth <= 0 || drawable.intrinsicHeight <= 0) return
        val fit = minOf(width.toFloat() / drawable.intrinsicWidth, height.toFloat() / drawable.intrinsicHeight)
        val edgeX = ((drawable.intrinsicWidth * fit * zoom - width) / 2f).coerceAtLeast(0f)
        val edgeY = ((drawable.intrinsicHeight * fit * zoom - height) / 2f).coerceAtLeast(0f)
        panX = panX.coerceIn(-edgeX, edgeX)
        panY = panY.coerceIn(-edgeY, edgeY)
        image.scaleX = zoom
        image.scaleY = zoom
        image.translationX = panX
        image.translationY = panY
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        stopSettling()
        movePages(0f)
        applyZoom()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val action = event.actionMasked
        if (action == MotionEvent.ACTION_DOWN) {
            stopSettling()
            downX = event.x
            downY = event.y
            lastX = downX
            lastY = downY
            startOffset = offset
            dragging = offset != 0f
            multiTouch = false
            velocity?.recycle()
            velocity = VelocityTracker.obtain()
        }
        if (action == MotionEvent.ACTION_POINTER_DOWN) {
            multiTouch = true
            if (offset != 0f) movePages(0f)
            val cancel = MotionEvent.obtain(event)
            cancel.action = MotionEvent.ACTION_CANCEL
            taps.onTouchEvent(cancel)
            cancel.recycle()
        }
        scale.onTouchEvent(event)
        if (!multiTouch) taps.onTouchEvent(event)
        velocity?.addMovement(event)

        if (action == MotionEvent.ACTION_POINTER_UP) {
            val remaining = if (event.actionIndex == 0) 1 else 0
            lastX = event.getX(remaining)
            lastY = event.getY(remaining)
        }
        if (action == MotionEvent.ACTION_MOVE && event.pointerCount == 1) {
            if (zoom > 1f) {
                panX += event.x - lastX
                panY += event.y - lastY
                applyZoom()
            } else if (!multiTouch && photos.size > 1 && width > 0) {
                val dx = event.x - downX
                val dy = event.y - downY
                if (abs(dx) > maxOf(configuration.scaledTouchSlop.toFloat(), abs(dy))) dragging = true
                if (dragging) {
                    val distance = startOffset + dx
                    val edge = distance > 0 && index == 0 || distance < 0 && index == photos.lastIndex
                    val travel = if (edge) distance * 0.2f else distance
                    movePages(travel.coerceIn(-width.toFloat(), width.toFloat()))
                }
            }
            lastX = event.x
            lastY = event.y
        }
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            velocity?.computeCurrentVelocity(1000)
            val speed = velocity?.xVelocity ?: 0f
            velocity?.recycle()
            velocity = null
            if (offset != 0f) {
                val fling = abs(offset) > configuration.scaledTouchSlop &&
                    abs(speed) > configuration.scaledMinimumFlingVelocity * 4 && speed * offset > 0
                val step = if (action == MotionEvent.ACTION_UP && (abs(offset) > width * 0.22f || fling)) {
                    if (offset < 0) 1 else -1
                } else 0
                land((index + step).coerceIn(photos.indices), speed)
            }
        }
        return true
    }

    private fun stopSettling() {
        settle?.removeAllUpdateListeners()
        settle?.cancel()
        settle = null
    }

    private fun land(next: Int, speed: Float) {
        val end = (index - next) * width.toFloat()
        val distance = abs(end - offset)
        if (distance < 1f || !ValueAnimator.areAnimatorsEnabled()) {
            finishSlide(next)
            return
        }
        settle = ValueAnimator.ofFloat(offset, end).apply {
            duration = (distance / maxOf(abs(speed), width * 3f) * 1000).toLong().coerceIn(85, 270)
            interpolator = DecelerateInterpolator()
            addUpdateListener {
                movePages(it.animatedValue as Float)
                if (it.animatedFraction >= 1f) finishSlide(next)
            }
            start()
        }
    }

    private fun finishSlide(next: Int) {
        if (next == index) {
            movePages(0f)
            return
        }
        zoomAt(1f, width / 2f, height / 2f)
        index = next
        showNeighbors()
    }

    fun close() {
        stopSettling()
        velocity?.recycle()
        velocity = null
        worker.shutdownNow()
        pages.clear()
    }
}
