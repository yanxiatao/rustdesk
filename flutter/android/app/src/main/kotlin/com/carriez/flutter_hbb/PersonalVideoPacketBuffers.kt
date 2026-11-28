package com.carriez.flutter_hbb

internal class PersonalVideoPacketBuffers {
    private val small = arrayOfNulls<ByteArray>(8)
    // A burst can fill all eight input queue slots with packets above the small-packet threshold.
    private val regular = arrayOfNulls<ByteArray>(8)

    fun acquire(size: Int): ByteArray {
        if (size > MAX_REUSABLE_BYTES) return ByteArray(size)
        val spare = if (size <= SMALL_PACKET_BYTES) small else regular
        val reusable = synchronized(spare) {
            var best = -1
            var bestSize = Int.MAX_VALUE
            for (index in spare.indices) {
                val buffer = spare[index] ?: continue
                if (buffer.size >= size && buffer.size < bestSize) {
                    best = index
                    bestSize = buffer.size
                    if (bestSize == size) break
                }
            }
            if (best == -1) null else spare[best].also { spare[best] = null }
        }
        if (reusable != null) return reusable
        // Round new arrays so nearby packet sizes can reuse them.
        val capacity = (size + ALLOCATION_STEP_BYTES - 1) / ALLOCATION_STEP_BYTES * ALLOCATION_STEP_BYTES
        return ByteArray(capacity)
    }

    fun recycle(bytes: ByteArray) {
        if (bytes.size > MAX_REUSABLE_BYTES) return
        val spare = if (bytes.size <= SMALL_PACKET_BYTES) small else regular
        synchronized(spare) {
            var smallest = 0
            for (index in spare.indices) {
                val buffer = spare[index]
                if (buffer == null) {
                    spare[index] = bytes
                    return
                }
                if (buffer.size < checkNotNull(spare[smallest]).size) smallest = index
            }
            if (bytes.size > checkNotNull(spare[smallest]).size) spare[smallest] = bytes
        }
    }

    private companion object {
        const val SMALL_PACKET_BYTES = 4 * 1024
        const val MAX_REUSABLE_BYTES = 512 * 1024
        const val ALLOCATION_STEP_BYTES = 4 * 1024
    }
}
