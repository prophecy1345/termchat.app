package app.termchat

import android.annotation.SuppressLint
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.graphics.Bitmap
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.SurfaceTexture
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
import android.view.TextureView
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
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
            // No line.destroy(): the camera may still be asking it, and would call that an error.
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

    /** 15 a second even in a dim room, where most would go down to 7 by themselves. */
    val pace = about[CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES].orEmpty()
        .filter { it.lower >= 15 }.minByOrNull { it.upper }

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
    private lateinit var preview: SurfaceTexture
    private var drawn: Surface? = null
    @Volatile private var over = false
    @Volatile private var device: CameraDevice? = null

    @SuppressLint("MissingPermission") // asked for at the press on Camera
    fun start(preview: SurfaceTexture) {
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
            drawn?.release()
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
        guard {
            // Set this late: a new size of the view sets its own.
            preview.setDefaultBufferSize(eye.size.width, eye.size.height)
            val both = listOf(Surface(preview).also { drawn = it }, reader.surface)
            val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
            both.forEach(request::addTarget)
            eye.pace?.let { request[CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE] = it }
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
 * Not a SurfaceView: on Android 10 one wiped everything drawn under it.
 */
@Composable
internal fun MyCamera(m: Model, id: ULong, modifier: Modifier) {
    val context = LocalContext.current
    val eye = remember { runCatching { Eye(context) } }
    val failed = { why: String -> m.main.post { m.note = "The camera: $why"; m.camera(id, false) }; Unit }
    val found = eye.getOrNull()
    if (found == null) {
        DisposableEffect(Unit) { failed(eye.exceptionOrNull()?.message ?: "it does not work"); onDispose { } }
        return
    }
    // Not when the view goes: it does that too between the whole screen and the chat.
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { m.camera(id, false) }
    var upright by remember { mutableStateOf(true) }
    val wide = found.size.width.toFloat() / found.size.height
    AndroidView(
        modifier = modifier.aspectRatio(if (upright) 1 / wide else wide).semantics { contentDescription = "What your camera sees" },
        factory = { Preview(it, found, { m.video?.line }, failed, { up -> upright = up }) },
    )
}

@SuppressLint("ViewConstructor") // only made here
private class Preview(
    context: Context,
    private val eye: Eye,
    private val line: () -> CallVideo?,
    private val failed: (String) -> Unit,
    private val upright: (Boolean) -> Unit,
) : TextureView(context), TextureView.SurfaceTextureListener {
    private var filming: Filming? = null
    private var placed: Triple<Int, Int, Int>? = null

    init {
        keepScreenOn = true
        surfaceTextureListener = this
    }

    private fun rotation() = display?.rotation ?: Surface.ROTATION_0

    private fun stop() {
        filming?.stop()
        filming = null
    }

    /** Android turns the picture for a phone held upright; the rest is on us. */
    private fun place() {
        val now = Triple(width, height, rotation())
        if (now == placed) return
        placed = now
        val (w, h, turned) = now
        upright(eye.turn(turned) % 2 == 1)
        setTransform(Matrix().apply {
            if (turned % 2 == 1) setScale(h.toFloat() / w, w.toFloat() / h, w / 2f, h / 2f)
            postRotate(-90f * turned, w / 2f, h / 2f)
        })
    }

    override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) {
        place()
        filming = Filming(eye, ::rotation, line, failed).also { it.start(surface) }
    }

    override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) = place()
    override fun onSurfaceTextureUpdated(surface: SurfaceTexture) = place()

    override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
        stop()
        return true
    }

    /** The app went to the background: Android keeps the texture, the camera must not go on. */
    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(visibility)
        if (visibility != VISIBLE) stop()
    }
}

/** The contact's camera, turned upright: over all of [modifier]'s place if it is held as that is, else whole. */
@Composable
internal fun TheirVideo(m: Model, who: String, modifier: Modifier) {
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
    Canvas(modifier.clipToBounds().semantics { contentDescription = "The camera of $who" }) {
        val shown = m.video?.shown ?: return@Canvas
        val (w, h) = shown.image.width.toFloat() to shown.image.height.toFloat()
        val (across, down) = if (shown.turn % 2 == 1) h to w else w to h
        val (x, y) = size.width / across to size.height / down
        val scale = if ((across > down) == (size.width > size.height)) maxOf(x, y) else minOf(x, y)
        withTransform({
            translate(center.x, center.y)
            rotate(90f * shown.turn, Offset.Zero)
            scale(scale, scale, Offset.Zero)
        }) { drawImage(shown.image, Offset(-w / 2, -h / 2)) }
    }
}
