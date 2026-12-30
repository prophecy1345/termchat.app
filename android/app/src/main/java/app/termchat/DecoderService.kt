package app.termchat

import android.app.Service
import android.content.Intent
import android.os.IBinder
import android.os.Process
import android.os.SharedMemory
import android.system.Os
import android.system.OsConstants
import app.termchat.engine.VideoDecoder
import app.termchat.engine.decodePicture
import java.nio.ByteBuffer
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/** Isolated decoder of images and of the video of calls: encoded bytes in, RGBA pixels in shared memory out. */
class DecoderService : Service() {
    private val decodeLock = ReentrantLock()

    private val binder = object : IDecoderService.Stub() {
        override fun decodeShared(input: SharedMemory, maxPixels: Long, output: SharedMemory): IntArray =
            decodeLock.withLock { decodeLocked(input, maxPixels, output) }

        override fun videoStart(output: SharedMemory) = synchronized(videoLock) {
            videoStop()
            video = VideoDecoder()
            videoOut = output.mapReadWrite()
            output.close()
        }

        override fun video(step: Int, slice: ByteArray): Int = synchronized(videoLock) {
            val out = videoOut ?: return 0
            val picture = runCatching { video?.decode(step.toUByte(), slice) }.getOrNull() ?: return 0
            if (picture.rgba.size > out.capacity()) return 0
            out.position(0)
            out.put(picture.rgba)
            if (picture.width == 640u) 1 else 2
        }
    }

    // ADR-107: apart from the images, which may take seconds.
    private val videoLock = Any()
    private var video: VideoDecoder? = null
    private var videoOut: ByteBuffer? = null

    private fun videoStop() {
        video?.destroy()
        video = null
        videoOut?.let { runCatching { SharedMemory.unmap(it) } }
        videoOut = null
    }

    override fun onDestroy() {
        synchronized(videoLock) { videoStop() }
        super.onDestroy()
    }

    override fun onCreate() {
        super.onCreate()
        // Isolated processes cannot write a temporary directory; Android loads
        // JNA's bundled native library directly instead.
        System.setProperty("jna.nounpack", "true")
    }

    override fun onBind(intent: Intent?): IBinder = binder

    private fun decodeLocked(input: SharedMemory, maxPixels: Long, output: SharedMemory): IntArray {
        var inputMap: ByteBuffer? = null
        var outputMap: ByteBuffer? = null
        try {
            if (BuildConfig.DEBUG && maxPixels == 0L) {
                Os.kill(Process.myPid(), OsConstants.SIGABRT)
            }
            val size = input.size
            if (size <= 0 || size > MAX_IMAGE_INPUT || maxPixels <= 0 || maxPixels > MAX_PIXELS) {
                error("outside the image limits")
            }
            val inputMapping = input.mapReadOnly()
            inputMap = inputMapping
            val bytes = ByteArray(size)
            try {
                inputMapping.get(bytes)
                SharedMemory.unmap(inputMapping)
                inputMap = null
                input.close()
                val picture = decodePicture(bytes, maxPixels.toULong())
                val width = picture.width.toInt()
                val height = picture.height.toInt()
                val rgba = picture.rgba
                try {
                    if (rgba.size > output.size) error("outside the image limits")
                    val outputMapping = output.mapReadWrite()
                    outputMap = outputMapping
                    outputMapping.put(rgba)
                    return intArrayOf(0, width, height, rgba.size)
                } finally {
                    rgba.fill(0)
                }
            } finally {
                bytes.fill(0)
            }
        } catch (_: Exception) {
            return cannotAnswer()
        } finally {
            inputMap?.let { runCatching { SharedMemory.unmap(it) } }
            outputMap?.let { runCatching { SharedMemory.unmap(it) } }
            runCatching { input.close() }
            runCatching { output.close() }
        }
    }

    companion object {
        const val MAX_IMAGE_INPUT = 25 * 1024 * 1024
        const val MAX_PIXELS = 40_000_000L
        const val MAX_SHOWN = 2_560
        const val ERROR_CANNOT = 1
        const val ANSWER_FIELDS = 4

        fun cannotAnswer() = intArrayOf(ERROR_CANNOT, 0, 0, 0)
    }
}
