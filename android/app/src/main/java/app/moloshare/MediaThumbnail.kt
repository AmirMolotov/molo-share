package app.moloshare

import android.content.Context
import android.content.ContentResolver
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.media.MediaDataSource
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import java.io.EOFException
import java.io.File
import java.io.FileInputStream

internal fun decodeImage(file: File, maxSize: Int): Bitmap = decodeImage(
    maxSize,
    { ImageDecoder.createSource(file) },
    { options -> BitmapFactory.decodeFile(file.path, options) },
)

internal fun decodeImage(resolver: ContentResolver, uri: Uri, maxSize: Int): Bitmap = decodeImage(
    maxSize,
    { ImageDecoder.createSource(resolver, uri) },
    { options -> resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, options) } },
)

private fun decodeImage(maxSize: Int, source: () -> ImageDecoder.Source, decode: (BitmapFactory.Options) -> Bitmap?): Bitmap {
    if (Build.VERSION.SDK_INT >= 28) {
        return ImageDecoder.decodeBitmap(source()) { decoder, info, _ ->
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            val longest = maxOf(info.size.width, info.size.height)
            if (longest > maxSize) {
                decoder.setTargetSize(
                    (info.size.width * maxSize.toLong() / longest).toInt().coerceAtLeast(1),
                    (info.size.height * maxSize.toLong() / longest).toInt().coerceAtLeast(1),
                )
            }
        }
    }
    val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    decode(options)
    check(options.outWidth > 0 && options.outHeight > 0)
    options.inJustDecodeBounds = false
    options.inSampleSize = 1
    while (maxOf(options.outWidth, options.outHeight) / options.inSampleSize > maxSize) {
        options.inSampleSize *= 2
    }
    return decode(options) ?: error("Unreadable image")
}

internal fun Context.thumbnail(url: String?, local: File?, video: Boolean, bytes: Long): Bitmap? {
    if (!video) {
        if (local != null) return decodeImage(local, THUMBNAIL_SIZE)
        val temporary = File.createTempFile("molo-thumbnail-", ".image", cacheDir)
        try {
            useHttp(requireNotNull(url), retryReadConnection = true) { connection ->
                connection.checkStatus()
                connection.inputStream.use { input -> temporary.outputStream().use { input.copyTo(it) } }
            }
            return decodeImage(temporary, THUMBNAIL_SIZE)
        } finally {
            temporary.delete()
        }
    }
    if (url != null) runCatching { remoteVideoFrame(url) }.getOrNull()?.let { return it }
    return VideoFrames(this, url, local, bytes).use { frames ->
        val point = (frames.duration / 5).coerceAtMost(60_000L)
        sequenceOf(point, -1L, 0L).distinct().firstNotNullOfOrNull { at ->
            runCatching { frames.at(at, THUMBNAIL_SIZE, accurate = false) }.getOrNull()
        }
    }
}

internal fun Context.remoteVideoFrame(url: String, at: Long? = null): Bitmap? {
    val source = Uri.parse(url)
    val path = source.encodedPath ?: return null
    if (!path.endsWith("/file")) return null
    val previewUrl = source.buildUpon().encodedPath(path.removeSuffix("/file") + "/thumbnail")
    if (at != null) previewUrl.appendQueryParameter("at", at.toString())
    return useHttp(previewUrl.build().toString(), retryReadConnection = true) { response ->
        response.checkStatus()
        if (at != null && response.getHeaderField("x-molo-frame-at") != at.toString()) return@useHttp null
        if (response.contentLengthLong !in 1L..2_097_152L) return@useHttp null
        response.inputStream.use(BitmapFactory::decodeStream)
    }
}

private const val THUMBNAIL_SIZE = 192

internal class VideoFrames(
    context: Context, url: String?, local: File?, bytes: Long, document: Uri? = null,
) : AutoCloseable {
    private val reader = MediaMetadataRetriever()

    init {
        try {
            if (document != null) reader.setDataSource(context, document)
            else if (local != null) FileInputStream(local).use { reader.setDataSource(it.fd) }
            else {
                val endpoint = requireNotNull(url)
                val length = if (bytes > 0) bytes else context.useHttp(endpoint) { connection ->
                    connection.requestMethod = "HEAD"
                    connection.checkStatus()
                    connection.contentLengthLong
                }
                check(length > 0) { "Video length unavailable" }
                reader.setDataSource(HttpMediaSource(context, endpoint, length))
            }
        } catch (error: Exception) {
            runCatching { reader.release() }
            throw error
        }
    }

    val duration: Long
        get() = reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)
            ?.toLongOrNull()?.coerceAtLeast(0L) ?: 5_000L

    fun at(position: Long, size: Int, accurate: Boolean): Bitmap? {
        val mode = if (accurate) MediaMetadataRetriever.OPTION_CLOSEST else MediaMetadataRetriever.OPTION_CLOSEST_SYNC
        val micros = if (position < 0) -1 else position * 1_000
        if (Build.VERSION.SDK_INT >= 27) {
            val scaled = runCatching { reader.getScaledFrameAtTime(micros, mode, size, size) }.getOrNull()
            if (scaled != null) return scaled
        }
        val frame = reader.getFrameAtTime(micros, mode) ?: return null
        val longest = maxOf(frame.width, frame.height)
        if (longest <= size) return frame
        return try {
            Bitmap.createScaledBitmap(frame, (frame.width * size / longest).coerceAtLeast(1),
                (frame.height * size / longest).coerceAtLeast(1), true)
        } finally {
            frame.recycle()
        }
    }

    override fun close() { reader.release() }
}

// Keep video thumbnail retrieval on the same LAN route as downloads. The decoder only
// requests the byte ranges it needs, including metadata near the end of large files.
private class HttpMediaSource(
    private val context: Context,
    private val url: String,
    private val length: Long,
) : MediaDataSource() {
    private val block = ByteArray(128 * 1024)
    private var start = -1L
    private var amount = 0

    @Synchronized
    override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
        if (size == 0) return 0
        if (position !in 0 until length) return -1
        if (position < start || position >= start + amount) {
            val end = position + minOf(block.size.toLong(), length - position) - 1
            start = -1L
            amount = 0
            context.useHttp(url) { connection ->
                connection.setRequestProperty("Range", "bytes=$position-$end")
                if (connection.responseCode != 206) throw EOFException("Video range unavailable")
                connection.inputStream.use { input ->
                    val wanted = (end - position + 1).toInt()
                    while (amount < wanted) {
                        val read = input.read(block, amount, wanted - amount)
                        if (read < 0) throw EOFException("Incomplete video range")
                        amount += read
                    }
                }
            }
            start = position
        }
        val skip = (position - start).toInt()
        val count = minOf(size, amount - skip)
        block.copyInto(buffer, offset, skip, skip + count)
        return count
    }

    override fun getSize(): Long = length
    override fun close() = Unit
}
