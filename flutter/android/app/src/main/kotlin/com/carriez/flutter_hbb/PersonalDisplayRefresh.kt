package com.carriez.flutter_hbb

internal fun personalDisplayRefreshMode(rates: List<Float>, requestedFps: Int): Int? {
    if (requestedFps <= 60) return null
    val target = requestedFps - 0.5f
    return rates.indices.filter { rates[it] >= target }.minByOrNull { rates[it] }
        ?: rates.indices.maxByOrNull { rates[it] }
}
