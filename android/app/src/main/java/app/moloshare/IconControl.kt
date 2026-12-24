package app.moloshare

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.widget.ImageButton
import android.widget.ImageView

internal fun Context.iconControl(icon: Int, label: String): ImageButton =
    ImageButton(this).apply {
        setBackgroundResource(R.drawable.molo_button)
        imageTintList = ColorStateList.valueOf(Appearance.accent(this@iconControl))
        scaleType = ImageView.ScaleType.CENTER
        setIcon(icon, label)
    }

internal fun ImageButton.setIcon(icon: Int, label: String) {
    setImageResource(icon)
    contentDescription = label
    tooltipText = label
}

internal fun Context.playerIcon(icon: Int, label: String): ImageButton =
    iconControl(icon, label).apply {
        background = RippleDrawable(
            ColorStateList.valueOf(0x33ffffff),
            null,
            GradientDrawable().apply { shape = GradientDrawable.OVAL; setColor(Color.WHITE) },
        )
        imageTintList = ColorStateList.valueOf(Color.WHITE)
        imageAlpha = 205
    }
