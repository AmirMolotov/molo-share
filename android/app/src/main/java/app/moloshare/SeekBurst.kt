package app.moloshare

internal class SeekBurst(private val doubleTapMillis: Long) {
    data class Jump(val target: Int, val offset: Int)

    private var side = 0
    private var lastTap = 0L
    private var taps = 0
    private var origin = 0
    private var target = 0

    fun tap(direction: Int, time: Long, position: Int, duration: Int): Jump? {
        if (duration <= 0) return null
        if (direction != side || time - lastTap > doubleTapMillis) reset()
        side = direction
        lastTap = time
        taps = (taps + 1).coerceAtMost(steps.size + 1)
        if (taps == 1) return null
        if (taps == 2) {
            origin = position.coerceIn(0, duration)
            target = origin
        }
        val distance = steps[taps - 2]
        target = (target + direction * distance).coerceIn(0L, duration.toLong()).toInt()
        return Jump(target, target - origin)
    }

    fun reset() {
        side = 0
        taps = 0
    }

    private companion object {
        val steps = longArrayOf(10_000, 12_000, 15_000, 18_000, 20_000)
    }
}
