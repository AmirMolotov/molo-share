package app.moloshare

import android.app.Activity
import android.content.Context
import android.os.Build
import android.view.View
import android.view.WindowInsetsController

internal object Appearance {
    private const val PREFERENCES = "molo-appearance"
    fun dark(context: Context): Boolean =
        context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE).getBoolean("dark", false)

    fun set(context: Context, dark: Boolean) {
        context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE).edit().putBoolean("dark", dark).apply()
    }

    fun theme(context: Context): Int = if (dark(context)) R.style.MoloDarkTheme else R.style.MoloTheme
    fun canvas(context: Context): Int = if (dark(context)) 0xff17171e.toInt() else 0xffeeedf8.toInt()
    fun foreground(context: Context): Int = if (dark(context)) 0xfff2eff9.toInt() else 0xff201c2d.toInt()
    fun secondary(context: Context): Int = if (dark(context)) 0xffc1bbd0.toInt() else 0xff555064.toInt()
    fun accent(context: Context): Int = if (dark(context)) 0xffd1acff.toInt() else 0xff6928d5.toInt()

    @Suppress("DEPRECATION")
    fun applyBars(activity: Activity, darkOverride: Boolean? = null, colorOverride: Int? = null) {
        val window = activity.window
        val decor = window.decorView
        val background = colorOverride ?: canvas(activity)
        window.statusBarColor = background
        window.navigationBarColor = background

        if (Build.VERSION.SDK_INT >= 30) {
            // Activities also call this from onCreate, before the decor has a window root.
            if (decor.isAttachedToWindow) {
                applyBarIcons(decor, darkOverride ?: dark(activity))
            } else {
                decor.post { applyBarIcons(decor, darkOverride ?: dark(activity)) }
            }
        } else {
            val flags = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR
            val base = decor.systemUiVisibility and flags.inv()
            decor.systemUiVisibility = base or if (darkOverride ?: dark(activity)) 0 else flags
        }
    }

    private fun applyBarIcons(decor: View, dark: Boolean) {
        if (!decor.isAttachedToWindow) return
        val flags = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or
            WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        decor.windowInsetsController?.setSystemBarsAppearance(if (dark) 0 else flags, flags)
    }
}
