package app.termchat

import android.Manifest
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.termchat.engine.CallState
import app.termchat.engine.CallView
import app.termchat.engine.VideoView
import kotlinx.coroutines.delay

fun micAllowed(context: Context) =
    context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

/** Runs what needs the microphone, after asking for it if it is not allowed. */
@Composable
internal fun withMic(m: Model, without: String = "a call cannot work without it") =
    withPermission(m, Manifest.permission.RECORD_AUDIO, "Android did not allow the microphone: $without.")

@Composable
private fun withPermission(m: Model, permission: String, refused: String): (() -> Unit) -> Unit {
    val context = LocalContext.current
    var next by remember { mutableStateOf<(() -> Unit)?>(null) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        if (ok) next?.invoke() else m.note = refused
        next = null
    }
    return { go ->
        if (context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED) go() else { next = go; ask.launch(permission) }
    }
}

/** ADR-098: the call of now, over every screen; nothing without one. */
@Composable
internal fun CallBar(m: Model, named: Boolean = true) {
    val call = m.call ?: return
    // Not over the lock screen (ADR-107, amendment 3).
    val video = call.video.takeIf { named }
    Column(Modifier.fillMaxWidth().background(Tc.surface).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        CallWords(m, call, named)
        if (video?.shown == true) TheirVideo(m, call.name, Modifier.fillMaxWidth().height((LocalConfiguration.current.screenHeightDp / 4).dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (video?.ours == true) MyCamera(m, call.id, Modifier.sizeIn(maxWidth = 120.dp, maxHeight = 120.dp))
            CallButtons(m, call, video) { if (m.callVideoOn && named) Flat("Full screen") { m.callSmall = false } }
        }
    }
}

/** The call with a camera on: the video on the whole screen, the buttons at the bottom. */
@Composable
internal fun CallScreen(m: Model, chat: (() -> Unit)?) {
    val call = m.call ?: return
    val video = call.video ?: return
    BackHandler(enabled = chat != null) { chat?.invoke() }
    Box(Modifier.fillMaxSize().background(Color.Black)) {
        if (video.shown) TheirVideo(m, call.name, Modifier.fillMaxSize())
        if (video.ours) {
            MyCamera(
                m, call.id,
                if (video.shown) Modifier.align(Alignment.TopEnd).safeDrawingPadding().padding(12.dp).sizeIn(maxWidth = 160.dp, maxHeight = 160.dp)
                else Modifier.align(Alignment.Center),
            )
        }
        Column(
            Modifier.align(Alignment.BottomCenter).fillMaxWidth().background(Tc.surface.copy(alpha = 0.85f))
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom)).padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            CallWords(m, call, true)
            if (m.note.isNotEmpty()) Text(m.note, style = Tc.small)
            CallButtons(m, call, video) { if (chat != null) Flat("Chat", onClick = chat) }
        }
    }
}

/** Somebody calls: two wide buttons in the middle of the screen, easy to hit. */
@Composable
private fun Ringing(m: Model, call: CallView, named: Boolean) {
    val mic = withMic(m)
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        CallWords(m, call, named)
        val wide = Modifier.fillMaxWidth().heightIn(min = 64.dp)
        Flat("Answer", modifier = wide) { mic { m.answerCall(call.id) } }
        Flat("Decline", color = Tc.danger, modifier = wide) { m.hangUp(call.id) }
        // A note can say more than a stranger may read.
        if (named && m.note.isNotEmpty()) Text(m.note, style = Tc.small)
    }
}

@Composable
private fun CallWords(m: Model, call: CallView, named: Boolean) {
    val video = call.video.takeIf { named }
    val who = if (named) call.name else ""
    var seconds by remember(call.seconds) { mutableStateOf(call.seconds?.toLong() ?: 0L) }
    LaunchedEffect(call.state, call.seconds) {
        while (call.state == CallState.TALKING) { delay(1000); seconds++ }
    }
    Text(
        when (call.state) {
            CallState.RINGING -> if (named) "$who is calling" else "Incoming call"
            CallState.CALLING -> "Calling $who…"
            CallState.CONNECTING -> "Connecting…"
            CallState.TALKING -> listOf(who.ifEmpty { "In a call" }, "%d:%02d".format(seconds / 60, seconds % 60)).joinToString(" · ")
        },
        style = Tc.name,
    )
    if (m.account?.tor() == true) Text("Over Tor the voice may lag", style = Tc.small)
    if (video != null) {
        if (video.ours) Text("Your camera is on", style = Tc.small.copy(color = Tc.lime))
        if (video.theirs && !video.shown) Text("$who turned the camera on", style = Tc.small)
        if (video.tooSlow) Text("Your camera went off: the network is too slow for it", style = Tc.small.copy(color = Tc.warn))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CallButtons(m: Model, call: CallView, video: VideoView?, more: @Composable () -> Unit) {
    val mic = withMic(m)
    val eye = withPermission(m, Manifest.permission.CAMERA, "Android did not allow the camera. The call goes on without it.")
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (call.state == CallState.RINGING) {
            Flat("Answer") { mic { m.answerCall(call.id) } }
            Flat("Decline", color = Tc.danger) { m.hangUp(call.id) }
        } else {
            Flat("Hang up", color = Tc.danger) { m.hangUp(call.id) }
            if (m.callHasSound) {
                Flat(if (m.callMuted) "Unmute" else "Mute") { m.muteCall(!m.callMuted) }
                Flat(if (m.callLoud) "Speaker off" else "Speaker") { m.loudCall(!m.callLoud) }
            }
            if (video != null) {
                Flat(if (video.ours) "Camera off" else "Camera") { if (video.ours) m.camera(call.id, false) else eye { m.camera(call.id, true) } }
                if (video.theirs) Flat(if (video.shown) "Hide" else "Show") { m.showVideo(call.id, !video.shown) }
            }
            more()
        }
    }
}

/**
 * A call over the lock screen. A screen of its own, so that the chats of an
 * unlocked app never show there; nor does the name (ADR-008).
 */
class CallActivity : ComponentActivity() {
    /** Until Android says otherwise: a call on screen when the phone locks must lose its name. */
    private var locked by mutableStateOf(true)

    override fun onResume() {
        super.onResume()
        locked = getSystemService(KeyguardManager::class.java).isKeyguardLocked
    }

    override fun onStop() {
        super.onStop()
        locked = true
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) {
            window.setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE)
        }
        setShowWhenLocked(true)
        setTurnScreenOn(true)
        val model = (application as TermchatApp).model
        setContent {
            TermchatTheme {
                Surface(Modifier.fillMaxSize()) {
                    val call = model.call
                    if (call?.state == CallState.RINGING) Ringing(model, call, named = !locked)
                    // Back leads to the chats, so no button for them here.
                    else if (!locked && model.callVideoOn) CallScreen(model, null)
                    else Column(Modifier.safeDrawingPadding(), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
                        CallBar(model, named = !locked)
                        // A note can say more than a stranger may read.
                        if (!locked && model.note.isNotEmpty()) Text(model.note, style = Tc.small, modifier = Modifier.padding(12.dp))
                    }
                }
            }
            if (model.call == null) LaunchedEffect(Unit) { finishAndRemoveTask() }
        }
    }
}

/** Lets a call go on in the background; started from the screen, by Call or Answer. */
class CallService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val note = notification(this, CHANNEL_LINK, "In a call", silent = true, open = CallActivity::class.java)
        if (Build.VERSION.SDK_INT >= 30) {
            startForeground(ID_CALL, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
        } else {
            startForeground(ID_CALL, note)
        }
        // Over before Android came to start it.
        if ((application as TermchatApp).model.call == null) stopSelf()
        return START_NOT_STICKY
    }

    companion object {
        fun start(context: Context) = context.startForegroundService(Intent(context, CallService::class.java))
        fun stop(context: Context) = context.stopService(Intent(context, CallService::class.java))
    }
}

/** Rings until [quiet]. Under a disguise it is an "Updated" like any other (ADR-079). */
internal fun ring(context: Context, visible: Boolean) {
    val screen = Intent(context, CallActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    // The system's notification would cover the buttons of CallBar.
    if (visible) context.startActivity(screen)
    val note = notification(context, CHANNEL_CALLS, "Incoming call", open = CallActivity::class.java)
    note.flags = (note.flags or Notification.FLAG_INSISTENT) and Notification.FLAG_AUTO_CANCEL.inv()
    if (Disguise.current(context) == Disguise.None) {
        note.fullScreenIntent = PendingIntent.getActivity(
            context, 1, screen, PendingIntent.FLAG_IMMUTABLE,
        )
    }
    context.getSystemService(NotificationManager::class.java).notify(ID_RING, note)
}

internal fun quiet(context: Context) = context.getSystemService(NotificationManager::class.java).cancel(ID_RING)
