package app.termchat

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.AudioRecord
import android.os.Handler
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import app.termchat.engine.Account
import app.termchat.engine.MessageView
import app.termchat.engine.VoicePlayer
import app.termchat.engine.VoiceRecorder
import app.termchat.engine.noVoicePlease
import app.termchat.engine.voiceClock
import app.termchat.engine.voiceMost
import kotlin.concurrent.thread

/** 60 ms, as the engine takes and gives it: 48 kHz, 16 bit. */
private const val PACKET_BYTES = 5760

/** Where a recording was begun, and the only place it goes to: a contact by fingerprint, or a group and its channel. */
data class VoicePlace(val chat: String?, val group: String? = null, val channel: String? = null)

/** Our own recording, before it is sent. */
class VoiceDraft(val place: VoicePlace, val recorder: VoiceRecorder) {
    var going by mutableStateOf(true)
    var sending by mutableStateOf(false)
    var packets by mutableStateOf(0u)
    @Volatile var mic: AudioRecord? = null
    var thread: Thread? = null
}

/** What plays now: received document [file], or our own recording if `null`. */
class VoicePlaying(val file: UInt?, val player: VoicePlayer) {
    val of = player.packets()
    var at by mutableStateOf(0u)
    var paused by mutableStateOf(false)
    /** The packet to go on from; -1: nowhere. */
    @Volatile var seek = -1
    @Volatile var over = false
}

/** ADR-099: records a voice message and plays one that came; on the main thread, but for the sound itself. */
class Voices(private val context: Context, private val m: Model, private val main: Handler) {
    var draft by mutableStateOf<VoiceDraft?>(null)
        private set
    var playing by mutableStateOf<VoicePlaying?>(null)
        private set
    /** Somebody talks or listens: the app does not lock itself, and the screen stays on. */
    val busy get() = draft?.going == true || playing?.paused == false

    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build()
    private val audio = context.getSystemService(AudioManager::class.java)
    // Music pauses meanwhile; a phone call or another player stops us.
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT).setAudioAttributes(attributes)
        .setOnAudioFocusChangeListener({
            if (it == AudioManager.AUDIOFOCUS_LOSS || it == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
                stop()
                playing?.paused = true
            }
        }, main).build()

    /** Opens the microphone: only on a press. */
    fun record(place: VoicePlace) {
        if (m.call != null) { m.note = "no voice messages during a call"; return }
        draft?.let { m.note = "a voice message in ${nameOf(it.place)} waits: send or delete it first"; return }
        silence()
        if (!focused()) return
        val d = runCatching { VoiceDraft(place, VoiceRecorder()) }.getOrElse { audio.abandonAudioFocusRequest(focus); m.note = it.message ?: "$it"; return }
        draft = d
        m.note = ""
        d.thread = sound("microphone", {
            microphone(PACKET_BYTES, { !d.going }, opened = { d.mic = it }) { pcm -> d.recorder.say(pcm).also { d.packets = d.recorder.packets() } }
        }) { error ->
            if (draft === d && d.going) {
                stop()
                m.note = "the recording stopped: ${error ?: "five minutes is the most"}"
            }
        }
    }

    /** Closes the microphone and keeps what was said. */
    fun stop() {
        val d = draft?.takeIf { it.going } ?: return
        d.going = false
        // Closed when this returns. A driver that hangs must not hang the app:
        // its thread closes the microphone as soon as it is let go.
        runCatching { d.mic?.stop() }
        d.thread?.join(1_000)
        audio.abandonAudioFocusRequest(focus)
        if (d.packets == 0u) drop()
    }

    /** What was said is wiped. */
    fun drop() {
        val d = draft ?: return
        stop()
        draft = null
        if (playing?.file == null) silence()
        d.recorder.destroy()
    }

    /** It stays here if it did not go. */
    fun send(go: (VoiceRecorder) -> Unit) {
        val d = draft?.takeIf { !it.going && !it.sending } ?: return
        d.sending = true
        m.slow({ go(d.recorder) }) { r ->
            d.sending = false
            r.onSuccess { if (draft === d) drop(); m.note = "" }
                .onFailure { if (draft === d) m.note = it.message ?: "$it" }
            m.changed()
        }
    }

    /** One at a time. [heard]: the speaker took some of it. */
    fun play(file: UInt?, open: () -> VoicePlayer, heard: () -> Unit) {
        if (m.call != null) { m.note = "no voice messages during a call"; return }
        stop()
        silence()
        if (!focused()) return
        val p = runCatching { VoicePlaying(file, open()) }.getOrElse { audio.abandonAudioFocusRequest(focus); m.note = it.message ?: "$it"; return }
        playing = p
        m.note = ""
        sound("speaker", {
            var asked = 0
            speaker(attributes, PACKET_BYTES, { p.over }) {
                // It asks again only when Android took what it was given.
                if (++asked == 2) main.post { runCatching(heard) }
                while (p.paused && !p.over) Thread.sleep(20)
                val to = p.seek
                if (to >= 0) {
                    p.player.seek(to.toUInt())
                    // Unless they moved on meanwhile.
                    if (p.seek == to) p.seek = -1
                }
                p.player.next().also { p.at = p.player.at() }
            }
        }) { error ->
            if (playing === p) {
                silence()
                if (error != null) m.note = "cannot play the voice message: $error"
            }
        }
    }

    fun pause(on: Boolean) {
        if (on || focused()) playing?.paused = on
    }

    /** Not during a phone call: it would record silence. */
    private fun focused(): Boolean {
        val ours = audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
        if (!ours) m.note = "another app has the sound now"
        return ours
    }

    fun silence() {
        val p = playing ?: return
        playing = null
        p.over = true
        p.player.destroy()
        if (draft?.going != true) audio.abandonAudioFocusRequest(focus)
    }

    /** The app left the screen, or a call began. */
    fun away() { stop(); silence() }

    /** Locked or wiped. */
    fun end() { drop(); silence() }

    /** The recording goes with its chat. */
    fun check(a: Account) {
        val place = draft?.place ?: return
        val there = runCatching {
            if (place.group == null) a.contacts().any { it.fingerprint == place.chat }
            else a.groups().firstOrNull { it.id == place.group }?.let { g ->
                place.channel == GENERAL_CHANNEL || a.groupChannels(g.index).any { it.id == place.channel && !it.former }
            } == true
        }.getOrDefault(true)
        if (!there) { drop(); m.note = "the voice message is gone with its chat" }
    }

    private fun nameOf(place: VoicePlace) = runCatching {
        val a = m.account
        if (place.group == null) a?.contacts()?.firstOrNull { it.fingerprint == place.chat }?.name
        else a?.groups()?.firstOrNull { it.id == place.group }?.name
    }.getOrNull() ?: "another chat"

    /** A thread of its own: whatever breaks there ends the sound, not the app. */
    private fun sound(what: String, run: () -> Unit, ended: (String?) -> Unit) = thread(name = "voice-$what") {
        android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_URGENT_AUDIO)
        val error = runCatching(run).exceptionOrNull()?.let { it.message ?: "$it" }
        main.post { ended(error) }
    }
}

/** The microphone button of the message box; nothing while recording is off. */
@Composable
internal fun VoiceMic(m: Model, place: VoicePlace, refused: Boolean = false) {
    if (!m.voiceOn || m.voices.draft?.place == place) return
    val mic = withMic(m, "nothing can be recorded without it")
    IconTap("mic", "Record a voice message", color = Tc.lime) {
        // ADR-100: the microphone does not open.
        if (refused) m.note = noVoicePlease() else mic { m.voices.record(place) }
    }
}

/** The recording of this chat, over its message box. Off the screen, the microphone closes. */
@Composable
internal fun VoiceBar(m: Model, place: VoicePlace, sends: Boolean = true, send: (VoiceRecorder) -> Unit) {
    val d = m.voices.draft?.takeIf { it.place == place } ?: return
    DisposableEffect(d) {
        onDispose {
            if (m.voices.draft === d) {
                m.voices.stop()
                if (m.voices.playing?.file == null) m.voices.silence()
            }
        }
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (d.going) IconText("mic", "Recording ${voiceClock(d.packets)} of ${voiceClock(voiceMost())}", Tc.mono, Tc.danger)
        else {
            IconText("mic", "Voice message", Tc.mono, Tc.lime)
            VoiceControls(m, null, d.packets, {}) { d.recorder.play() }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (d.going) Flat("Stop") { m.voices.stop() }
            else Flat("Send", enabled = sends && !d.sending) { m.voices.send(send) }
            Flat("Delete", enabled = !d.sending, color = Tc.dim) { m.voices.drop() }
        }
    }
}

/** Play; while it plays, Pause, how far it is, and a bar to move along. Decoded only after the tap. */
@Composable
internal fun VoiceControls(m: Model, file: UInt?, packets: UInt, heard: () -> Unit, open: () -> VoicePlayer) {
    val p = m.voices.playing?.takeIf { it.file == file }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        if (p == null) {
            Flat("Play") { m.voices.play(file, open, heard); m.changed() }
            Text(voiceClock(packets), style = Tc.small)
            return@Row
        }
        Flat(if (p.paused) "Resume" else "Pause") { m.voices.pause(!p.paused) }
        // Where the finger is, until the sound is there.
        var held by remember(p) { mutableStateOf<Float?>(null) }
        val at = held ?: p.at.toFloat()
        Slider(
            at, { held = it }, Modifier.weight(1f).semantics { contentDescription = "Place in the voice message" },
            valueRange = 0f..p.of.toFloat(),
            onValueChangeFinished = { held?.let { p.at = it.toUInt(); p.seek = it.toInt() }; held = null },
            colors = SliderDefaults.colors(thumbColor = Tc.lime, activeTrackColor = Tc.lime, inactiveTrackColor = Tc.line),
        )
        Text("${voiceClock(at.toUInt())} of ${voiceClock(p.of)}", style = Tc.small)
    }
}

/** On every screen with messages: the sound ends when they leave it, and with its message. */
@Composable
internal fun VoiceWatch(m: Model, screen: Any, messages: List<MessageView>) {
    DisposableEffect(screen) { onDispose { m.voices.silence() } }
    val file = m.voices.playing?.file ?: return
    if (messages.none { it.fileId == file && it.voicePackets != null }) SideEffect { m.voices.silence() }
}

/** Whoever talks or listens does not touch the screen. */
@Composable
internal fun VoiceKeepsScreen(m: Model) {
    val view = LocalView.current
    val on = m.voices.busy
    DisposableEffect(on) {
        view.keepScreenOn = on
        onDispose { view.keepScreenOn = false }
    }
}
