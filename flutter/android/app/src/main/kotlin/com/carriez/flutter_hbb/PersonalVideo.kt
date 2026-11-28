package com.carriez.flutter_hbb

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.util.Log
import androidx.annotation.Keep
import ffi.FFI
import io.flutter.view.TextureRegistry
import java.nio.ByteBuffer
import java.util.ArrayDeque
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

@Keep
class PersonalVideo(private val textures: TextureRegistry) {
    private val main = Handler(Looper.getMainLooper())
    private val decoders = java.util.concurrent.ConcurrentHashMap<Long, Decoder>()
    @Volatile private var closed = false

    private fun <T> onMain(action: () -> T): T {
        if (Looper.myLooper() == Looper.getMainLooper()) return action()
        val task = FutureTask(action)
        check(main.post(task)) { "Flutter texture thread is closed" }
        return task.get(5, TimeUnit.SECONDS)
    }

    private fun realtimeFps(caps: MediaCodecInfo.VideoCapabilities, width: Int, height: Int): Int {
        // The bitstream limit bounds the search but does not measure decoding speed.
        val limit = caps.getSupportedFrameRatesFor(width, height).upper.toInt()
        if (Build.VERSION.SDK_INT >= 29) {
            val points = caps.supportedPerformancePoints
            if (points != null) {
                if (points.isEmpty()) return 0
                var covered = 0
                var upper = limit
                while (covered < upper) {
                    val fps = upper - (upper - covered) / 2
                    val target = MediaCodecInfo.VideoCapabilities.PerformancePoint(width, height, fps)
                    if (points.any { it.covers(target) }) covered = fps else upper = fps - 1
                }
                return covered
            }
        }
        return caps.getAchievableFrameRatesFor(width, height)?.upper?.toInt()?.coerceAtMost(limit) ?: 0
    }

    @Keep
    fun open(token: Long, mime: String, width: Int, height: Int): Boolean {
        if (closed || Build.VERSION.SDK_INT < 23 || width <= 0 || height <= 0) return false
        val candidates = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
            .asSequence()
            .filter { info ->
                !info.isEncoder && info.supportedTypes.any { it.equals(mime, true) } &&
                    (if (Build.VERSION.SDK_INT >= 29) info.isHardwareAccelerated else
                        !info.name.startsWith("OMX.google.") && !info.name.startsWith("c2.android."))
            }
            .mapNotNull { info ->
                val caps = info.getCapabilitiesForType(mime).videoCapabilities
                if (caps == null || !caps.isSizeSupported(width, height)) return@mapNotNull null
                info to realtimeFps(caps, width, height)
            }
        val codecInfo = candidates.maxByOrNull { it.second }?.first ?: run {
            Log.i("PersonalVideo", "No hardware decoder advertises $mime at ${width}x$height")
            return false
        }
        val producer = onMain {
            if (closed) null else textures.createSurfaceProducer().also { it.setSize(width, height) }
        } ?: return false
        var opened: Decoder? = null
        try {
            val decoder = Decoder(token, codecInfo, mime, width, height, producer)
            opened = decoder
            decoder.start()
            check(decoders.putIfAbsent(token, decoder) == null) { "Duplicate decoder token" }
            if (closed) {
                close(token)
                return false
            }
        } catch (error: Exception) {
            if (opened == null) {
                onMain { producer.release() }
            } else {
                decoders.remove(token, opened)
                opened.stop()
            }
            throw error
        }
        return true
    }

    @Keep
    fun queue(token: Long, data: ByteBuffer, key: Boolean, pts: Long) {
        val decoder = decoders[token]
        if (decoder == null && closed) return
        checkNotNull(decoder) { "Decoder is closed" }.enqueue(data, key, pts)
    }

    @Keep
    fun close(token: Long) { decoders.remove(token)?.stop() }

    fun dispose() {
        closed = true
        FFI.setPersonalVideo(this, false)
        for (token in decoders.keys.toList()) close(token)
    }

    private class Packet(val data: ByteArray, val size: Int, val key: Boolean, val pts: Long, val revision: Int)
    private data class OutputSize(val width: Int, val height: Int, val estimatedFps: Int)
    private class FrameTiming(var pts: Long, var started: Long)

    private class FrameTimings {
        private val frames = kotlin.collections.ArrayDeque<FrameTiming>(MAX_TRACKED_FRAMES)
        private var highestPts = Long.MIN_VALUE
        val size get() = frames.size

        fun put(frame: FrameTiming): FrameTiming? {
            if (frame.pts > highestPts || frames.isEmpty()) {
                highestPts = frame.pts
            } else {
                val index = find(frame.pts)
                if (index >= 0) return frames.set(index, frame)
            }
            frames.addLast(frame)
            return null
        }

        fun remove(pts: Long): FrameTiming? {
            val first = frames.firstOrNull() ?: return null
            if (first.pts == pts) return frames.removeFirst()
            val index = find(pts)
            return if (index >= 0) frames.removeAt(index) else null
        }

        fun removeOldest() = frames.removeFirst()

        fun recycleAll(free: ArrayDeque<FrameTiming>) {
            for (index in frames.indices) free.addLast(frames[index])
            frames.clear()
            highestPts = Long.MIN_VALUE
        }

        private fun find(pts: Long): Int {
            // Recent PTS often match first even when older render callbacks never arrive.
            for (index in frames.lastIndex downTo 0) {
                if (frames[index].pts == pts) return index
            }
            return -1
        }
    }

    private companion object {
        const val MAX_TRACKED_FRAMES = 256
    }

    private inner class Decoder(
        val token: Long, val info: MediaCodecInfo, val mime: String,
        var width: Int, var height: Int,
        val producer: TextureRegistry.SurfaceProducer
    ) : TextureRegistry.SurfaceProducer.Callback {
        private val packets = ArrayBlockingQueue<Packet>(8)
        private val buffers = PersonalVideoPacketBuffers()
        @Volatile private var running = true
        @Volatile private var available = true
        @Volatile private var revision = 0
        @Volatile private var failure: Exception? = null
        private val maxInputSize: Int = maxOf(width.toLong() * height, 1024L * 1024L)
            .also { check(it <= Int.MAX_VALUE) { "MediaCodec input size exceeds Int" } }.toInt()
        private val codecThread = HandlerThread("video-codec-$token")
        private lateinit var handler: Handler
        private val pumpPosted = AtomicBoolean(false)

        // All codec state and timestamps below are confined to the callback thread.
        private var codec: MediaCodec? = null
        private var codecRevision = 0
        private val inputIndices = ArrayDeque<Int>()
        private val queuedFrames = FrameTimings()
        private val awaitingRender = FrameTimings()
        private val freeTimings = ArrayDeque<FrameTiming>()
        private var decodedSize: OutputSize? = null
        private var latestIndex = -1
        private var latestPts = 0L
        private var latestSize: OutputSize? = null
        private var latestTiming: FrameTiming? = null

        private val pump = Runnable {
            pumpPosted.set(false)
            runCurrent { feedInput() }
        }

        private val present = Runnable {
            val active = codec ?: return@Runnable
            if (!isCurrent(active) || latestIndex < 0) return@Runnable
            runCurrent {
                val index = latestIndex
                latestIndex = -1
                latestTiming?.let { timing ->
                    // Older Android releases may omit callbacks even for rendered frames.
                    if (awaitingRender.size >= MAX_TRACKED_FRAMES) {
                        freeTimings.addLast(awaitingRender.removeOldest())
                    }
                    awaitingRender.put(timing)?.let { freeTimings.addLast(it) }
                }
                latestTiming = null
                active.releaseOutputBuffer(index, true)
                val size = checkNotNull(latestSize)
                FFI.onPersonalVideoSubmitted(token, producer.id(), size.width, size.height, latestPts, size.estimatedFps)
            }
        }

        fun start() {
            codecThread.start()
            handler = Handler(codecThread.looper)
            onMain { producer.setCallback(this) }
        }

        fun enqueue(data: ByteBuffer, key: Boolean, pts: Long) {
            failure?.let { throw IllegalStateException("MediaCodec failed", it) }
            if (!running || !available) return
            val packetRevision = revision
            val size = data.remaining()
            check(size <= maxInputSize) { "Compressed frame exceeds the decoder input size" }
            val bytes = buffers.acquire(size)
            var queued = false
            try {
                data.get(bytes, 0, size)
                if (!running || !available || packetRevision != revision) return
                val packet = Packet(bytes, size, key, pts, packetRevision)
                queued = packets.offer(packet, 1, TimeUnit.SECONDS)
                check(queued) { "MediaCodec input queue is full" }
                if (!running || !available || packetRevision != revision) {
                    if (packets.remove(packet)) queued = false
                    return
                }
                postPump()
            } finally {
                if (!queued) buffers.recycle(bytes)
            }
        }

        override fun onSurfaceCreated() {
            if (!running || available) return
            available = true
            FFI.onPersonalVideoSurface(token)
            postPump()
        }

        override fun onSurfaceDestroyed() {
            if (!running) return
            available = false
            revision++
            discardPackets()
            postPump()
        }

        private fun postPump() {
            if (running && pumpPosted.compareAndSet(false, true)) {
                check(handler.post(pump) || !running) { "MediaCodec thread is closed" }
            }
        }

        private fun isCurrent(active: MediaCodec): Boolean =
            running && available && active === codec && revision == codecRevision

        private inline fun runCurrent(action: () -> Unit) {
            if (!running) return
            try {
                action()
            } catch (error: Exception) {
                if (error is IllegalStateException && (!available || revision != codecRevision)) {
                    Log.v("PersonalVideo", "Recreating decoder after Surface change", error)
                } else {
                    fail(error)
                }
            }
        }

        private val callbacks = object : MediaCodec.Callback() {
            override fun onInputBufferAvailable(active: MediaCodec, index: Int) {
                if (!isCurrent(active)) return
                runCurrent {
                    inputIndices.addLast(index)
                    feedInput()
                }
            }

            override fun onOutputBufferAvailable(active: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
                if (!isCurrent(active)) return
                runCurrent {
                    if (decodedSize == null) readOutputSize(active.getOutputFormat(index))
                    val pts = info.presentationTimeUs
                    if (latestIndex >= 0) {
                        active.releaseOutputBuffer(latestIndex, false)
                    } else {
                        check(handler.post(present)) { "MediaCodec presentation thread is closed" }
                    }
                    latestIndex = index
                    latestPts = pts
                    latestSize = checkNotNull(decodedSize)
                    latestTiming?.let { freeTimings.addLast(it) }
                    latestTiming = queuedFrames.remove(pts)
                }
            }

            override fun onOutputFormatChanged(active: MediaCodec, format: MediaFormat) {
                if (isCurrent(active)) runCurrent { readOutputSize(format) }
            }

            override fun onError(active: MediaCodec, error: MediaCodec.CodecException) {
                if (isCurrent(active)) fail(error)
            }
        }

        private fun createCodec(): MediaCodec {
            val codec = MediaCodec.createByCodecName(info.name)
            try {
                val format = MediaFormat.createVideoFormat(mime, width, height)
                format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, maxInputSize)
                val caps = info.getCapabilitiesForType(mime)
                if (Build.VERSION.SDK_INT >= 30 && caps.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency)) {
                    format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                }
                codec.setCallback(callbacks, handler)
                codec.setOnFrameRenderedListener({ active, pts, renderedAt ->
                    if (!isCurrent(active)) return@setOnFrameRenderedListener
                    val timing = awaitingRender.remove(pts)
                    if (timing != null) {
                        val micros = (renderedAt - timing.started).coerceAtLeast(0) / 1000
                        freeTimings.addLast(timing)
                        FFI.onPersonalVideoRendered(token, micros, info.name)
                    }
                }, handler)
                codec.configure(format, onMain { producer.surface }, null, 0)
                codec.start()
                return codec
            } catch (error: Exception) {
                codec.release()
                throw error
            }
        }

        private fun readOutputSize(format: MediaFormat) {
            val codedWidth = format.getInteger(MediaFormat.KEY_WIDTH)
            val codedHeight = format.getInteger(MediaFormat.KEY_HEIGHT)
            val nextWidth = if (format.containsKey("crop-right") && format.containsKey("crop-left"))
                format.getInteger("crop-right") - format.getInteger("crop-left") + 1 else codedWidth
            val nextHeight = if (format.containsKey("crop-bottom") && format.containsKey("crop-top"))
                format.getInteger("crop-bottom") - format.getInteger("crop-top") + 1 else codedHeight
            check(nextWidth in 1..codedWidth && nextHeight in 1..codedHeight) {
                "MediaCodec reported an invalid crop size"
            }
            val caps = info.getCapabilitiesForType(mime).videoCapabilities
            val estimatedFps = if (caps != null && caps.isSizeSupported(codedWidth, codedHeight))
                realtimeFps(caps, codedWidth, codedHeight) else 0
            if (width != nextWidth || height != nextHeight) {
                width = nextWidth
                height = nextHeight
                onMain { producer.setSize(width, height) }
            }
            decodedSize = OutputSize(nextWidth, nextHeight, estimatedFps)
        }

        private fun feedInput() {
            val currentRevision = revision
            if (!available || codecRevision != currentRevision) {
                releaseCodec()
                codecRevision = currentRevision
            }
            if (!available) return
            if (codec == null) {
                while (true) {
                    val next = packets.peek() ?: return
                    if (!available || next.revision > currentRevision || revision != currentRevision) return
                    if (next.key && next.revision == currentRevision) break
                    // The Surface thread may clear the queue while we inspect its head.
                    if (packets.remove(next)) buffers.recycle(next.data)
                }
                codec = createCodec()
            }
            val active = checkNotNull(codec)
            while (isCurrent(active) && inputIndices.isNotEmpty()) {
                val packet = packets.peek() ?: break
                if (packet.revision > currentRevision || !isCurrent(active)) break
                if (!packets.remove(packet)) continue
                try {
                    if (packet.revision != currentRevision || !isCurrent(active)) continue
                    val index = inputIndices.removeFirst()
                    val input = checkNotNull(active.getInputBuffer(index))
                    check(input.capacity() >= packet.size) { "Compressed frame exceeds codec input buffer" }
                    input.clear()
                    input.put(packet.data, 0, packet.size)
                    check(queuedFrames.size < MAX_TRACKED_FRAMES) { "MediaCodec output has stalled" }
                    val started = System.nanoTime()
                    val timing = freeTimings.pollFirst()?.apply {
                        pts = packet.pts
                        this.started = started
                    } ?: FrameTiming(packet.pts, started)
                    queuedFrames.put(timing)?.let { freeTimings.addLast(it) }
                    active.queueInputBuffer(index, 0, packet.size, packet.pts, 0)
                } finally {
                    buffers.recycle(packet.data)
                }
            }
        }

        private fun releaseCodec() {
            val previous = codec
            codec = null
            inputIndices.clear()
            decodedSize = null
            latestIndex = -1
            latestTiming?.let { freeTimings.addLast(it) }
            latestTiming = null
            handler.removeCallbacks(present)
            queuedFrames.recycleAll(freeTimings)
            awaitingRender.recycleAll(freeTimings)
            if (previous != null) {
                try { previous.stop() } catch (error: Exception) { Log.w("PersonalVideo", "Codec stop failed", error) }
                try { previous.release() } catch (error: Exception) { Log.w("PersonalVideo", "Codec release failed", error) }
            }
        }

        private fun fail(error: Exception) {
            if (!running) return
            failure = error
            Log.e("PersonalVideo", "Surface decoding failed", error)
            FFI.onPersonalVideoError(token, error.message ?: error.javaClass.simpleName)
            stop()
        }

        private fun discardPackets() {
            while (true) buffers.recycle((packets.poll() ?: return).data)
        }

        @Synchronized fun stop() {
            if (!running) return
            running = false
            discardPackets()
            if (!::handler.isInitialized) {
                main.post { producer.release() }
                return
            }
            check(handler.post {
                releaseCodec()
                codecThread.quitSafely()
                main.post { producer.release() }
            }) { "MediaCodec thread is closed" }
        }
    }
}
