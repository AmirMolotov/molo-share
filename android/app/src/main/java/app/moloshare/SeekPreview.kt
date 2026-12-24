package app.moloshare

import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import java.util.concurrent.Executors

/** Decodes keyframes while dragging and refines the most recent frame when the thumb settles. */
internal class SeekPreview(
    private val remote: ((Int) -> Bitmap?)?,
    private val open: () -> VideoFrames,
) : AutoCloseable {
    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private var frames: VideoFrames? = null // worker thread only
    private var hasRemoteFrames = remote != null // worker thread only
    private var busy = false
    private var closed = false
    private var generation = 0
    private var pending: Request? = null

    private data class Request(val position: Int, val generation: Int, val show: (Bitmap?) -> Unit, val exact: Boolean = false)
    private val refine = Runnable {
        pending = latest?.copy(exact = true)
        next()
    }
    private var latest: Request? = null

    fun request(position: Int, show: (Bitmap?) -> Unit) {
        if (closed || latest?.position == position) return
        val request = Request(position, generation, show)
        latest = request
        pending = request
        main.removeCallbacks(refine)
        main.postDelayed(refine, 220L)
        next()
    }

    fun cancel() {
        generation++
        main.removeCallbacks(refine)
        pending = null
        latest = null
    }

    private fun next() {
        if (busy) return
        val request = pending ?: return
        pending = null
        busy = true
        worker.execute {
            val hostFrame = if (hasRemoteFrames) {
                try {
                    remote?.invoke(request.position).also { if (it == null) hasRemoteFrames = false }
                } catch (error: ShareStatusException) {
                    if (error.status == 404) hasRemoteFrames = false
                    null
                } catch (_: Exception) {
                    null
                }
            } else null
            val bitmap = hostFrame ?: runCatching {
                val reader = frames ?: open().also { frames = it }
                reader.at(request.position.toLong(), 256, accurate = request.exact)
            }.getOrNull()
            main.post {
                busy = false
                if (hostFrame != null && generation == request.generation && latest?.position == request.position) {
                    main.removeCallbacks(refine)
                    if (pending?.position == request.position && pending?.exact == true) pending = null
                }
                if (!closed && generation == request.generation &&
                    (bitmap != null && !request.exact || latest?.position == request.position)
                ) request.show(bitmap)
                else bitmap?.recycle()
                next()
            }
        }
    }

    override fun close() {
        if (closed) return
        closed = true
        cancel()
        worker.execute { runCatching { frames?.close() } }
        worker.shutdown()
    }
}
