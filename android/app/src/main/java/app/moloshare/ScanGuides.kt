package app.moloshare

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.view.View

internal class ScanGuides(context: Context) : View(context) {
    private val corners = Path()
    private val density = resources.displayMetrics.density
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeJoin = Paint.Join.ROUND
        strokeCap = Paint.Cap.ROUND
    }

    override fun onSizeChanged(width: Int, height: Int, oldWidth: Int, oldHeight: Int) {
        val side = minOf(width * 0.72f, height * 0.64f, 304 * density)
        val left = (width - side) / 2f
        val top = (height - side) / 2f
        val right = left + side
        val bottom = top + side
        val length = side * 0.13f
        corners.rewind()
        corners.moveTo(left, top + length)
        corners.lineTo(left, top)
        corners.lineTo(left + length, top)
        corners.moveTo(right - length, top)
        corners.lineTo(right, top)
        corners.lineTo(right, top + length)
        corners.moveTo(right, bottom - length)
        corners.lineTo(right, bottom)
        corners.lineTo(right - length, bottom)
        corners.moveTo(left + length, bottom)
        corners.lineTo(left, bottom)
        corners.lineTo(left, bottom - length)
    }

    override fun onDraw(canvas: Canvas) {
        paint.color = 0xb0000000.toInt()
        paint.strokeWidth = 6 * density
        canvas.drawPath(corners, paint)
        paint.color = Color.WHITE
        paint.strokeWidth = 3 * density
        canvas.drawPath(corners, paint)
    }
}
