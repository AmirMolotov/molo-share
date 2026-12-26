package app.moloshare

import android.annotation.SuppressLint
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.os.Handler
import android.util.Size
import android.view.SurfaceHolder
import kotlin.math.abs

// Camera2 callbacks and this session's lifecycle run on the activity's main handler.
@Suppress("DEPRECATION")
internal class ScanCamera(
    private val manager: CameraManager,
    private val holder: SurfaceHolder,
    private val handler: Handler,
    private val canDecode: () -> Boolean,
    private val onPreviewReady: () -> Unit,
    private val onFrame: (ByteArray, Int, Int) -> Unit,
    private val onFailure: () -> Unit,
) : AutoCloseable {
    private var device: CameraDevice? = null
    private var capture: CameraCaptureSession? = null
    private var frames: ImageReader? = null
    private var previewSize: Size? = null
    private var continuousFocus = false
    private var configuring = false
    private var closed = false
    var previewReady = false
        private set

    @SuppressLint("MissingPermission") // ScanActivity checks permission before creating the session.
    fun open() {
        cameraOperation {
            val id = manager.cameraIdList.firstOrNull {
                manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) ==
                    CameraCharacteristics.LENS_FACING_BACK
            } ?: error("No rear camera")
            val characteristics = manager.getCameraCharacteristics(id)
            continuousFocus = characteristics.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES)
                ?.contains(CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE) == true
            val outputs = checkNotNull(characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP))
            val analysis = checkNotNull(outputs.getOutputSizes(ImageFormat.YUV_420_888)
                ?.minByOrNull { abs(it.width - 1280) + abs(it.height - 720) })
            val preview = checkNotNull(outputs.getOutputSizes(SurfaceHolder::class.java)
                ?.minByOrNull { abs(it.width - analysis.width) + abs(it.height - analysis.height) })
            previewSize = preview
            holder.setFixedSize(preview.width, preview.height)
            frames = ImageReader.newInstance(analysis.width, analysis.height, ImageFormat.YUV_420_888, 2).apply {
                setOnImageAvailableListener({ source -> cameraOperation { readFrame(source) } }, handler)
            }
            manager.openCamera(id, object : CameraDevice.StateCallback() {
                override fun onOpened(opened: CameraDevice) {
                    if (closed) {
                        opened.close()
                        return
                    }
                    device = opened
                    surfaceChanged()
                }

                override fun onDisconnected(opened: CameraDevice) = cameraLost(opened)
                override fun onError(opened: CameraDevice, error: Int) = cameraLost(opened)
            }, handler)
        }
    }

    fun surfaceChanged() {
        val opened = device ?: return
        val size = previewSize ?: return
        val frame = holder.surfaceFrame
        if (closed || configuring || !holder.surface.isValid || frame.width() != size.width ||
            frame.height() != size.height) return
        configuring = true
        cameraOperation { startPreview(opened) }
    }

    private fun startPreview(opened: CameraDevice) {
        val surfaces = listOf(holder.surface, checkNotNull(frames).surface)
        val request = opened.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
            surfaces.forEach(::addTarget)
            if (continuousFocus) set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
        }.build()
        opened.createCaptureSession(surfaces, object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(session: CameraCaptureSession) {
                if (closed) {
                    session.close()
                    return
                }
                capture = session
                cameraOperation {
                    session.setRepeatingRequest(request, null, handler)
                    previewReady = true
                    onPreviewReady()
                }
            }

            override fun onConfigureFailed(session: CameraCaptureSession) {
                session.close()
                fail()
            }
        }, handler)
    }

    private fun readFrame(source: ImageReader) {
        if (closed) return
        val image = try {
            source.acquireLatestImage()
        } catch (_: IllegalStateException) {
            return
        } ?: return
        image.use {
            if (!canDecode()) return
            // The Camera2 Y plane has a pixel stride of 1, but rows may contain padding.
            val luma = it.planes.firstOrNull() ?: return
            val crop = it.cropRect
            val width = crop.width()
            val height = crop.height()
            val buffer = luma.buffer
            val start = buffer.position() + crop.top * luma.rowStride + crop.left
            if (width <= 0 || height <= 0 || luma.pixelStride != 1 ||
                start.toLong() + (height - 1L) * luma.rowStride + width > buffer.limit()) return
            val bytes = ByteArray(width * height)
            for (row in 0 until height) {
                buffer.position(start + row * luma.rowStride)
                buffer.get(bytes, row * width, width)
            }
            onFrame(bytes, width, height)
        }
    }

    private fun cameraLost(opened: CameraDevice) {
        if (device !== opened) opened.close()
        fail()
    }

    private inline fun cameraOperation(action: () -> Unit) {
        try {
            action()
        } catch (_: android.hardware.camera2.CameraAccessException) {
            fail()
        } catch (_: RuntimeException) {
            fail()
        }
    }

    private fun fail() {
        if (closed) return
        close()
        onFailure()
    }

    override fun close() {
        if (closed) return
        closed = true
        previewReady = false
        capture?.let { runCatching { it.close() } }
        device?.let { runCatching { it.close() } }
        frames?.let { runCatching { it.close() } }
    }
}
