package app.termchat

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.os.Build
import android.os.PowerManager
import android.os.SystemClock
import app.termchat.engine.CallVoice
import kotlin.concurrent.thread

/**
 * ADR-098: the microphone and the speaker of one call, with the system's echo
 * canceller. Two threads of its own: whatever breaks here ends the call, not
 * the app. [failed] gets the reason, on one of those threads.
 */
class CallSound(context: Context, private val voice: CallVoice, private val failed: (String) -> Unit) {
    private val audio = context.getSystemService(AudioManager::class.java)
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
        .build()
    // Music pauses meanwhile.
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT).setAudioAttributes(attributes).build()
    // At the ear the screen goes dark, so that a cheek hangs up nothing.
    private val ear: PowerManager.WakeLock? = context.getSystemService(PowerManager::class.java).run {
        if (isWakeLockLevelSupported(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK)) {
            newWakeLock(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK, "termchat:call")
        } else null
    }
    private val size = voice.bytes().toInt()

    @Volatile private var over = false
    /** How often the microphone went off and on: odd is off. Changed on the main thread only. */
    @Volatile private var turns = 0

    fun mute(on: Boolean) {
        if (on != (turns % 2 == 1)) turns += 1
    }

    @SuppressLint("WakelockTimeout") // stop() lets go of it, and the relay ends any call after 4 hours
    fun start() {
        audio.mode = AudioManager.MODE_IN_COMMUNICATION
        audio.requestAudioFocus(focus)
        headset()
        ear?.acquire()
        part("microphone") { microphone(size, { over }, { turns }, say = voice::say) }
        part("speaker") { speaker(attributes, size, { over }, voice::hear) }
    }

    fun stop() {
        if (over) return
        over = true
        voice.destroy()
        loud(false)
        if (Build.VERSION.SDK_INT >= 31) audio.clearCommunicationDevice()
        audio.abandonAudioFocusRequest(focus)
        audio.mode = AudioManager.MODE_NORMAL
        ear?.let { if (it.isHeld) it.release() }
    }

    /** Off with video: the phone is not at the ear, and a hand would darken the screen. */
    fun ear(on: Boolean) {
        val ear = ear ?: return
        if (over || on == ear.isHeld) return
        if (on) @SuppressLint("WakelockTimeout") ear.acquire() else ear.release()
    }

    /** The loudspeaker, or back to the ear or the headset. */
    fun loud(on: Boolean) {
        if (Build.VERSION.SDK_INT < 31) {
            @Suppress("DEPRECATION")
            audio.isSpeakerphoneOn = on
        } else if (on) {
            use(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
        } else {
            audio.clearCommunicationDevice()
            headset()
        }
    }

    /** A wired one the system finds by itself; a Bluetooth one has to be asked for. */
    private fun headset() {
        if (Build.VERSION.SDK_INT >= 31) use(AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLUETOOTH_SCO)
    }

    private fun use(vararg types: Int) {
        if (Build.VERSION.SDK_INT < 31) return
        audio.availableCommunicationDevices.firstOrNull { it.type in types }?.let { audio.setCommunicationDevice(it) }
    }

    private fun part(what: String, run: () -> Unit) = thread(name = "call-$what") {
        android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_URGENT_AUDIO)
        // After stop() the voice is gone, and using it throws: that is the end, not an error.
        runCatching(run).onFailure { if (!over) failed("$what: ${it.message ?: it}") }
    }
}

/**
 * The microphone in pieces of [size] bytes, until [over] or [say] is `false`.
 * [turns]: how often it was muted and back; odd is muted, and nothing is said.
 * [opened] gets the recorder: whoever stops it from outside need not wait for a read.
 */
@SuppressLint("MissingPermission") // asked for before; without it the recorder does not start
internal fun microphone(size: Int, over: () -> Boolean, turns: () -> Int = { 0 }, opened: (AudioRecord) -> Unit = {}, say: (ByteArray) -> Boolean) {
    val rate = 48_000
    val least = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
    val mic = AudioRecord(
        MediaRecorder.AudioSource.VOICE_COMMUNICATION, rate, AudioFormat.CHANNEL_IN_MONO,
        AudioFormat.ENCODING_PCM_16BIT, maxOf(least, 2 * size),
    )
    // Most phones have them on for this source already.
    val effects = listOfNotNull(
        if (AcousticEchoCanceler.isAvailable()) AcousticEchoCanceler.create(mic.audioSessionId) else null,
        if (NoiseSuppressor.isAvailable()) NoiseSuppressor.create(mic.audioSessionId) else null,
    )
    val pcm = ByteArray(size)
    try {
        check(mic.state == AudioRecord.STATE_INITIALIZED) { "Android did not open it" }
        effects.forEach { it.enabled = true }
        opened(mic)
        if (over()) return
        mic.startRecording()
        // After a turn the recorder still holds what was said before it.
        val held = mic.bufferSizeInFrames * 2 / size + 1
        var turn = turns()
        var stale = 0
        while (!over()) {
            var n = 0
            while (n < size && !over()) {
                val got = mic.read(pcm, n, size - n)
                check(got > 0) { "it stopped ($got)" }
                n += got
            }
            val now = turns()
            if (now != turn) {
                turn = now
                stale = held
            } else if (now % 2 == 0 && stale > 0) {
                stale--
            } else if (now % 2 == 0 && !over() && !say(pcm)) return
        }
    } finally {
        effects.forEach { it.release() }
        mic.release()
        pcm.fill(0)
    }
}

/** The speaker, until [over] or [next] has no more. */
internal fun speaker(attributes: AudioAttributes, size: Int, over: () -> Boolean, next: () -> ByteArray?) {
    val format = AudioFormat.Builder().setSampleRate(48_000)
        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build()
    val least = AudioTrack.getMinBufferSize(48_000, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT)
    val track = AudioTrack.Builder().setAudioAttributes(attributes).setAudioFormat(format)
        .setBufferSizeInBytes(maxOf(least, size + size / 2)).build()
    try {
        track.play()
        while (!over()) {
            // write() waits until there is room: that is the clock here.
            val pcm = next() ?: break
            val put = track.write(pcm, 0, pcm.size)
            check(put == pcm.size || over()) { "it stopped ($put)" }
        }
        // What it still holds; a wireless headset is a little behind.
        track.stop()
        val until = SystemClock.elapsedRealtime() + track.bufferSizeInFrames / 48 + 300
        while (!over() && SystemClock.elapsedRealtime() < until) Thread.sleep(20)
    } finally {
        track.release()
    }
}
