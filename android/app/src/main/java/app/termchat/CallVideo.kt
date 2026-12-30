package app.termchat

import android.annotation.SuppressLint
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.graphics.Bitmap
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.Image
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Process
import android.os.SharedMemory
import android.util.Size
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import app.termchat.engine.CallVideo
import app.termchat.engine.CameraPlane
import java.io.IOException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/** A picture of theirs; [turn]: quarter turns clockwise that put it upright. */
class VideoFrame(val image: ImageBitmap, val turn: Int)

/**
 * ADR-107: the video of one call. The contact's pictures are decoded in the
 * isolated process of [DecoderService]; here only pixels of two known sizes
 * arrive. [failed] gets the reason, on a thread of its own.
 */
class CallPictures(private val context: Context, val line: CallVideo, private val failed: (String) -> Unit) {
    var shown by mutableStateOf<VideoFrame?>(null)
        private set

    fun clear() { shown = null }

    /** Until the engine ends the video. */
    fun start() = thread(name = "call-screen") {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY)
        var sandbox: Sandbox? = null
        // One is drawn, one may still be on its way there.
        val images = arrayOfNulls<Bitmap>(3)
        var n = 0
        try {
            while (true) {
                val p = line.next() ?: break
                try {
                    val box = sandbox ?: Sandbox(context.applicationContext).also { sandbox = it }
                    val size = when (box.decoder.video(p.step.toInt(), p.slice)) {
                        1 -> Size(640, 360)
                        2 -> Size(352, 288)
                        else -> { line.broken(); continue }
                    }
                    n = (n + 1) % images.size
                    val image = images[n]?.takeIf { it.width == size.width }
                        ?: Bitmap.createBitmap(size.width, size.height, Bitmap.Config.ARGB_8888).also { images[n] = it }
                    box.pixels.position(0)
                    image.copyPixelsFromBuffer(box.pixels)
                    shown = VideoFrame(image.asImageBitmap(), p.turn.toInt())
                } catch (e: Exception) {
                    // Its process is gone; a press on Show starts another.
                    sandbox?.close()
                    sandbox = null
                    line.broken()
                    failed(e.message ?: "$e")
                }
            }
        } finally {
            sandbox?.close()
            shown = null
            line.destroy()
        }
    }

    private class Sandbox(private val context: Context) : ServiceConnection {
        private val bound = CompletableFuture<IBinder>()
        private val memory = SharedMemory.create("termchat-video", 640 * 360 * 4)
        val pixels = memory.mapReadWrite()
        val decoder: IDecoderService

        init {
            try {
                val intent = Intent(context, DecoderService::class.java)
                if (!context.bindService(intent, this, Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT)) throw IOException("no decoder")
                decoder = IDecoderService.Stub.asInterface(bound.get(10, TimeUnit.SECONDS))
                decoder.videoStart(memory)
            } catch (e: Exception) {
                close()
                throw e
            }
        }

        override fun onServiceConnected(name: ComponentName?, binder: IBinder) { bound.complete(binder) }
        override fun onServiceDisconnected(name: ComponentName?) = Unit
        override fun onNullBinding(name: ComponentName?) { bound.completeExceptionally(IOException("no decoder")) }

        fun close() {
            runCatching { context.unbindService(this) }
            SharedMemory.unmap(pixels)
            memory.close()
        }
    }
}

/** The camera for a call: the front one, or whichever there is. */
private class Eye(context: Context) {
    val manager: CameraManager = context.getSystemService(CameraManager::class.java)
    private val all = manager.cameraIdList.associateWith(manager::getCameraCharacteristics)
    val id = all.entries.firstOrNull { it.value[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_FRONT }?.key
        ?: all.keys.firstOrNull() ?: throw IOException("this phone has none")
    private val about = all.getValue(id)
    private val front = about[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_FRONT
    private val sensor = about[CameraCharacteristics.SENSOR_ORIENTATION] ?: 0

    /** The smallest that is large enough: 640 × 480 nearly everywhere. */
    val size: Size = about[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP]
        ?.getOutputSizes(ImageFormat.YUV_420_888).orEmpty()
        .filter { it.width >= 640 && it.height >= 360 }
        .minByOrNull { it.width * it.height } ?: throw IOException("its pictures are too small")

    /** Quarter turns clockwise that put its picture upright on a screen turned by [rotation]. */
    fun turn(rotation: Int): Int = (sensor / 90 + if (front) rotation else 4 - rotation) % 4
}

/** Films from [start] to [stop], for the preview and, while there is a [line], for the call. */
private class Filming(
    private val eye: Eye,
    private val rotation: () -> Int,
    private val line: () -> CallVideo?,
    private val failed: (String) -> Unit,
) : CameraDevice.StateCallback() {
    private val thread = HandlerThread("call-camera", Process.THREAD_PRIORITY_URGENT_DISPLAY).apply { start() }
    private val hand = Handler(thread.looper)
    private val reader = ImageReader.newInstance(eye.size.width, eye.size.height, ImageFormat.YUV_420_888, 2)
    private var last = 0L
    private lateinit var preview: Surface
    @Volatile private var over = false
    @Volatile private var device: CameraDevice? = null

    @SuppressLint("MissingPermission") // asked for at the press on Camera
    fun start(preview: Surface) {
        this.preview = preview
        reader.setOnImageAvailableListener({ r -> r.acquireLatestImage()?.use { guard { film(it) } } }, hand)
        guard { eye.manager.openCamera(eye.id, this, hand) }
    }

    /** The preview may go away as soon as this returns. */
    fun stop() {
        over = true
        device?.close()
        hand.post {
            device?.close()
            reader.close()
            thread.quitSafely()
        }
    }

    private fun guard(what: () -> Unit) = runCatching(what).onFailure { lost(it.message ?: "$it") }.let {}

    private fun lost(why: String) {
        if (!over) failed(why)
    }

    private fun film(image: Image) {
        // 15 a second; cameras give 30.
        if (over || image.timestamp - last < 60_000_000) return
        val line = line() ?: return
        if (!line.wants()) return
        last = image.timestamp
        val (y, u, v) = image.planes.map { p ->
            val bytes = ByteArray(p.buffer.remaining())
            p.buffer.get(bytes)
            CameraPlane(bytes, p.rowStride.toUInt(), p.pixelStride.toUInt())
        }
        line.film(image.width.toUInt(), image.height.toUInt(), y, u, v, eye.turn(rotation()).toUByte())
    }

    override fun onOpened(camera: CameraDevice) {
        device = camera
        if (over) return camera.close()
        val both = listOf(preview, reader.surface)
        guard {
            val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
            both.forEach(request::addTarget)
            @Suppress("DEPRECATION") // what replaced it needs Android 9
            camera.createCaptureSession(both, object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) =
                    guard { if (!over) session.setRepeatingRequest(request.build(), null, hand) }
                override fun onConfigureFailed(session: CameraCaptureSession) = lost("Android did not start it")
            }, hand)
        }
    }

    override fun onDisconnected(camera: CameraDevice) {
        camera.close()
        lost("another app took it")
    }

    override fun onError(camera: CameraDevice, error: Int) {
        camera.close()
        lost("Android says error $error")
    }
}

/**
 * What our camera sees. The camera lives as long as this is on the screen: with
 * the app in the background or the phone locked it is off (ADR-107, amendment 3).
 */
@Composable
internal fun MyCamera(m: Model, id: ULong) {
    val context = LocalContext.current
    val eye = remember { runCatching { Eye(context) } }
    val failed = { why: String -> m.main.post { m.note = "The camera: $why"; m.camera(id, false) }; Unit }
    val found = eye.getOrNull()
    if (found == null) {
        DisposableEffect(Unit) { failed(eye.exceptionOrNull()?.message ?: "it does not work"); onDispose { } }
        return
    }
    var upright by remember { mutableStateOf(true) }
    val (long, short) = 120.dp to 120.dp * found.size.height / found.size.width
    AndroidView(
        modifier = (if (upright) Modifier.size(short, long) else Modifier.size(long, short))
            .semantics { contentDescription = "What your camera sees" },
        factory = {
            SurfaceView(it).apply {
                keepScreenOn = true
                holder.setFixedSize(found.size.width, found.size.height)
                holder.addCallback(object : SurfaceHolder.Callback {
                    private var filming: Filming? = null
                    private fun rotation() = display?.rotation ?: Surface.ROTATION_0

                    override fun surfaceCreated(holder: SurfaceHolder) {
                        filming = Filming(found, ::rotation, { m.video?.line }, failed).also { f -> f.start(holder.surface) }
                    }

                    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
                        upright = found.turn(rotation()) % 2 == 1
                    }

                    override fun surfaceDestroyed(holder: SurfaceHolder) {
                        filming?.stop()
                        filming = null
                        m.camera(id, false)
                    }
                })
            }
        },
    )
}

/** The contact's camera, turned upright, as large as fits above the chat. */
@Composable
internal fun TheirVideo(m: Model, who: String) {
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
    val tall = (LocalConfiguration.current.screenHeightDp * 0.45f).dp
    // Its shape alone: the pictures themselves only draw, 15 times a second.
    val shape by remember { derivedStateOf { m.video?.shown?.run { if (turn % 2 == 1) image.height.toFloat() / image.width else image.width.toFloat() / image.height } ?: (16f / 9) } }
    Canvas(Modifier.fillMaxWidth().heightIn(max = tall).aspectRatio(shape, matchHeightConstraintsFirst = shape < 1).semantics { contentDescription = "The camera of $who" }) {
        val shown = m.video?.shown ?: return@Canvas
        val (w, h) = shown.image.width.toFloat() to shown.image.height.toFloat()
        val (across, down) = if (shown.turn % 2 == 1) h to w else w to h
        val scale = minOf(size.width / across, size.height / down)
        withTransform({
            translate(center.x, center.y)
            rotate(90f * shown.turn, Offset.Zero)
            scale(scale, scale, Offset.Zero)
        }) { drawImage(shown.image, Offset(-w / 2, -h / 2)) }
    }
}
