package app.termchat

import android.os.SystemClock
import org.unifiedpush.android.connector.INSTANCE_DEFAULT
import org.unifiedpush.android.connector.UnifiedPush
import android.app.ActivityManager
import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.util.Base64
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.termchat.engine.BookNote
import app.termchat.engine.BookView
import app.termchat.engine.BookmarkView
import app.termchat.engine.HighlightView
import app.termchat.engine.CallState
import app.termchat.engine.PictureDecoder
import app.termchat.engine.Account
import app.termchat.engine.Event
import app.termchat.engine.Listener
import app.termchat.engine.MessageKey
import app.termchat.engine.backupId
import app.termchat.engine.imagePixelLimit
import java.io.File
import kotlin.concurrent.thread

/** Minutes without a touch before the app locks itself; no "never" (ADR-021). */
val LOCK_CHOICES = listOf(1, 5, 15, 30)

/** What another app shared: text, or one file read into memory (at most 25 MiB). */
class Share(val text: String?, val name: String?, val bytes: ByteArray?, val place: Boolean = false, val book: Boolean = false)

/** ADR-071: a resolved jump target. `row` is a validated hint; the key is stable. */
data class JumpTarget(val key: MessageKey, val row: UInt? = null)

sealed interface Screen {
    data object Start : Screen
    data object Chats : Screen
    data object Search : Screen
    data class Chat(val index: UInt, val ask: String? = null, val target: JumpTarget? = null) : Screen
    data class Group(val index: UInt, val target: JumpTarget? = null) : Screen
    data object Invite : Screen
    data object Add : Screen
    data class Settings(val tab: Int = 0) : Screen
    data object News : Screen
    data object Bridges : Screen
    /** ADR-028: our devices, on the main one. */
    data object Devices : Screen
    /** ADR-028: this new device's link code. */
    data object LinkCode : Screen
    /** ADR-102: the books, and the open one ([Model.reading]). */
    data object Books : Screen
    data object Book : Screen
    /** A group thread (W2): its root and the flat answers to it. */
    data class Thread(val index: UInt, val root: app.termchat.engine.MessageKey, val target: JumpTarget? = null) : Screen
}

/** Everything on screen; the engine reports through [Listener] on its own thread. */
class Model(private val context: Context) : Listener {
    val dir: String = context.filesDir.absolutePath
    val stateWrapper = StateKeyStore(context.applicationContext)
    /** ADR-083: lets a restart reopen an account open in "stay connected". */
    val resume = ResumeStore(context.applicationContext, java.io.File(context.filesDir, "resume"))
    /** ADR-097: a file carried by hand on its way to or from where the person keeps it; only ciphertext. */
    val carried get() = java.io.File(context.cacheDir, "carried") // a wipe takes the folder: asked for anew
    internal val main = Handler(Looper.getMainLooper())
    /** ADR-099: the voice message being recorded or played. */
    val voices = Voices(context, this, main)

    init {
        // One an app killed meanwhile left behind.
        carried.delete()
    }

    var account by mutableStateOf<Account?>(null)
        private set
    var screen by mutableStateOf<Screen>(Screen.Start)
    /** Bumped on every change, so screens re-read the account. */
    var version by mutableIntStateOf(0)
        private set
    var note by mutableStateOf("")
    /** Text or a file shared from another app, waiting for the user to pick a chat. */
    var share by mutableStateOf<Share?>(null)
    /** The latest share asked for; an older import that ends later is dropped (audit G7, 2026-11-30d). */
    var shareSeq = 0
    /** The chat or group whose local icon is being chosen. */
    var picking by mutableStateOf<app.termchat.engine.Place?>(null)
    val foldedGroups = androidx.compose.runtime.mutableStateMapOf<String, Boolean>()
    /** ADR-074: the channel open in each group by group id, kept while a thread is open; in memory only. */
    val groupChannel = androidx.compose.runtime.mutableStateMapOf<String, String>()
    var notice by mutableStateOf<String?>(null)
    var aiForm by mutableStateOf(false)
    var wipeAnyway by mutableStateOf<String?>(null)
    /** What was typed in a thread's composer, and which thread it belongs to. */
    var threadDraft by mutableStateOf("")
    var threadDraftKey by mutableStateOf("")
    /** The message the draft changes, or none: it is a new answer. */
    var threadEdit by mutableStateOf<MessageKey?>(null)
    var leaving by mutableStateOf(false)
    /** Shown on the first-run screen after a wipe. */
    var wipedNote by mutableStateOf("")
    /** Counts wipes, so the first-run screen looks at the disk again. */
    var wipes by mutableIntStateOf(0)
        private set
    var busy by mutableStateOf(false)
    /** Codex 2026-12-21 #8: the clock since boot, sleep included: setting
     *  the wall clock back must not stretch an unlocked session. */
    var lastInput = SystemClock.elapsedRealtime()
    /** The app is on screen (between onStart and onStop). */
    var visible = false

    /** ADR-044 amendment 1: this phone's pixel limit for the image viewer. */
    val imagePixels: ULong by lazy {
        val activity = context.getSystemService(ActivityManager::class.java)
        val memory = ActivityManager.MemoryInfo()
        activity.getMemoryInfo(memory)
        imagePixelLimit(activity.isLowRamDevice, memory.totalMem.toULong())
    }

    // Plain settings, like the terminal's settings.json (ADR-008); wiped with the state.
    private val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
    var showFormatting by mutableStateOf(prefs.getBoolean("show_formatting", true))
        private set

    fun toggleFormatting() {
        showFormatting = !showFormatting
        prefs.edit().putBoolean("show_formatting", showFormatting).apply()
    }

    var notify by mutableStateOf(prefs.getBoolean("notify", false))
        private set
    /** Keep the relay connection while the app is in the background (ADR-012). */
    var stay by mutableStateOf(prefs.getBoolean("stay", false))
        private set
    /** ADR-041: delivery receipts on, read receipts off and mutual, by default. */
    var receipts by mutableStateOf(prefs.getBoolean("receipts", true))
        private set
    var readReceipts by mutableStateOf(prefs.getBoolean("read_receipts", false))
        private set

    /** ADR-068: set a status and see the contacts'; off by default. */
    var statusEnabled by mutableStateOf(prefs.getBoolean("status", false))
        private set

    /** Rule 18: AI contacts leave no trace until this is on or one exists. */
    var aiContactsOn by mutableStateOf(prefs.getBoolean("ai_contacts", false))
        private set

    fun aiContactsOn(on: Boolean) {
        aiContactsOn = on
        prefs.edit().putBoolean("ai_contacts", on).apply()
        changed()
    }

    /** AI menus and buttons: the setting is on, or an AI contact already exists. */
    fun aiShown() = aiContactsOn || account?.aiContacts()?.isNotEmpty() == true

    /** ADR-091: messages to contacts on the same Wi-Fi go from phone to phone; off by default. */
    var nearbyOn by mutableStateOf(prefs.getBoolean("nearby", false))
        private set
    private var nearby: Nearby? = null

    fun nearbyOn(on: Boolean) {
        nearbyOn = on
        prefs.edit().putBoolean("nearby", on).apply()
        account?.setNearby(on)
        nearbySync()
        changed()
    }

    /** ADR-097: messages to a contact in a file, carried by hand; off by default. */
    var carryOn by mutableStateOf(prefs.getBoolean("carry", false))
        private set

    fun carryOn(on: Boolean) {
        carryOn = on
        prefs.edit().putBoolean("carry", on).apply()
        account?.setCarry(on)
        changed()
    }

    /** ADR-098: voice calls; off by default. */
    var callsOn by mutableStateOf(prefs.getBoolean("calls", false))
        private set
    /** The call of now, as the engine last said. */
    var call by mutableStateOf<app.termchat.engine.CallView?>(null)
        private set
    private var sound: CallSound? = null
    var callHasSound by mutableStateOf(false)
        private set
    var callMuted by mutableStateOf(false)
        private set
    var callLoud by mutableStateOf(false)
        private set
    /** The video of the call gave the screen back to the chat. */
    var callSmall by mutableStateOf(false)
    val callVideoOn get() = call?.video?.run { ours || shown } == true
    val callFull get() = callVideoOn && !callSmall

    /** ADR-107: video in calls; off by default. */
    var videoOn by mutableStateOf(prefs.getBoolean("video", false))
        private set
    /** The pictures of the call of now, from the first camera on. */
    var video by mutableStateOf<CallPictures?>(null)
        private set

    /** ADR-099: record voice messages; off by default. Received ones play either way. */
    var voiceOn by mutableStateOf(prefs.getBoolean("voice_messages", false))
        private set

    fun voiceOn(on: Boolean) {
        voiceOn = on
        prefs.edit().putBoolean("voice_messages", on).apply()
        if (!on) voices.drop()
    }

    /** ADR-100: contacts are asked not to send any; off by default. */
    var noVoiceOn by mutableStateOf(prefs.getBoolean("no_voice", false))
        private set

    /** ADR-102: the open book; its text and key go with [closeBook]. */
    var reading by mutableStateOf<Reading?>(null)
        private set

    /** ADR-104: the volume keys turn the pages of a book; off by default. */
    var volumeTurns by mutableStateOf(prefs.getBoolean("volume_turns", false))
        private set

    fun volumeTurns(on: Boolean) {
        volumeTurns = on
        prefs.edit().putBoolean("volume_turns", on).apply()
    }

    /** What the volume keys turn now: only the page itself, and never while they are needed for sound. */
    fun volumePage(): Reading? =
        reading?.takeIf { volumeTurns && screen == Screen.Book && !it.covered && call == null && !voices.busy }

    /** The engine keeps the switch: a backup with books turns it on. */
    fun booksOn(on: Boolean, erase: Boolean = false) = bookSlow { it.setBooks(on, erase) }

    /** Erasing overwrites the files, up to 256 MiB: not on the main thread. */
    fun bookSlow(work: (Account) -> Unit) {
        val a = account ?: return
        slow({ work(a) }) { r ->
            if (account !== a) return@slow
            r.onFailure { notice = it.message ?: "$it" }
            changed()
        }
    }

    fun bookDo(work: (Account) -> Unit) {
        val a = account ?: return
        runCatching { work(a) }.onFailure { notice = it.message ?: "$it" }
        changed()
    }

    /** ADR-044, ADR-102: a book's pictures are decoded in the isolated process only. */
    private val bookDecoder = object : PictureDecoder {
        override fun decode(bytes: ByteArray) = runCatching { DecoderSandbox.decode(context, bytes, imagePixels) }.getOrNull()
    }

    /** [start] begins it off the main thread; the engine says how it went. */
    fun addBook(start: (PictureDecoder) -> Unit) = slow({ start(bookDecoder) }) { r ->
        r.onFailure { if (account != null) notice = it.message ?: "$it" }
        changed()
    }

    /** [at]: a place in chapter [chapter] to go to at once; the way back is where the book was left. */
    fun openBook(id: String, chapter: UInt = 0u, at: Spot? = null) {
        val a = account ?: return
        val from = screen
        closeBook()
        slow({
            val open = a.openBook(id)
            // Asked for anew, and after opening: that mends a place outside the book.
            val book = a.books().firstOrNull { it.id == id } ?: error("this book is gone")
            Reading(book, open, open.chapters(), open.pages(), Page(book.chapter, open.chapter(book.chapter), Spot(book.paragraph.toInt())))
        }) { r ->
            // Locked, or gone elsewhere meanwhile.
            if (account !== a || screen != from) r.getOrNull()?.open?.destroy()
            else r.onSuccess { reading = it; screen = Screen.Book; if (at != null) jump(it, chapter, at) }.onFailure { notice = it.message ?: "$it" }
        }
    }

    /** A page on, or back if [by] is -1; past the chapter's end is the next one. */
    fun turn(r: Reading, by: Int) {
        r.turned()
        if (r.page.laid == null) return
        if (r.page.turn(by)) return r.leafed()
        val chapter = r.page.chapter.toInt() + by
        if (chapter in r.chapters.indices) turnTo(r, chapter.toUInt(), if (by < 0) Spot.END else Spot(0)) { r.back.lastOrNull()?.note = null }
    }

    /** By the contents, a bookmark or the like: [Reading.back] leads back. */
    fun jump(r: Reading, chapter: UInt, spot: Spot) {
        turnTo(r, chapter, spot) { r.leave() }
    }

    /** To the text of a footnote, its first paragraph pointed out. One on this page is only pointed out. */
    fun jumpToNote(r: Reading, n: BookNote) {
        val spot = Spot(n.paragraph.toInt(), found = Int.MAX_VALUE)
        if (n.chapter == r.page.chapter && r.page.point(spot)) return
        turnTo(r, n.chapter, spot) { r.leave(n.end) }
    }

    fun jumpBack(r: Reading) {
        val to = r.back.lastOrNull() ?: return
        turnTo(r, to.chapter, to.spot) { r.back.remove(to); r.turned() }
    }

    fun jumpToPage(r: Reading, number: UInt) = slow({ r.open.pagePlace(number) }) { p ->
        if (reading !== r) return@slow
        p.onSuccess { jump(r, it.chapter, Spot(it.paragraph.toInt(), it.into.toInt())) }.onFailure { notice = it.message ?: "$it" }
    }

    /** ADR-104: a book added again takes over from the copy that was here. */
    var bookAgain by mutableStateOf<Event.BookAgain?>(null)

    fun replaceBook(b: Event.BookAgain) {
        val a = account ?: return
        slow({ a.replaceBook(b.old, b.new) }) { r ->
            if (account !== a) return@slow
            r.onSuccess { if (!it) notice = "The two copies differ, so both stay." }.onFailure { notice = it.message ?: "$it" }
            changed()
        }
    }

    /** [arrive]: once the chapter is read, before it is shown; without it nothing has changed. */
    private fun turnTo(r: Reading, chapter: UInt, spot: Spot, arrive: () -> Unit) {
        if (chapter == r.page.chapter) {
            r.asked++
            arrive()
            r.page.go(spot)
            return
        }
        val asked = ++r.asked
        slow({ Page(chapter, r.open.chapter(chapter), spot) }) { page ->
            // Went elsewhere meanwhile.
            if (reading !== r || r.asked != asked) return@slow
            page.onSuccess { arrive(); r.page = it; savePlace() }.onFailure { notice = it.message ?: "$it" }
        }
    }

    /** ADR-104: marks the selected text; one with other ends takes the place of [Selection.old]. */
    fun highlight(r: Reading, s: Selection, colour: UByte, note: String) {
        val new = HighlightView(r.page.chapter, s.from.place(), s.to.place(), colour, note)
        bookDo { a ->
            a.setHighlight(r.open, new)
            s.old?.takeIf { it.from != new.from || it.to != new.to }?.let { a.removeHighlight(r.open, it) }
            r.selected = null
        }
    }

    fun quote(r: Reading, s: Selection) = bookDo { a ->
        share = Share(a.quoteBook(r.open, r.page.chapter, s.from.place(), s.to.place()), null, null, book = true)
        r.selected = null
    }

    /** A quote is being looked for in our books: [QuoteSearch] shows it. */
    var quoting by mutableStateOf(false)

    fun findQuote(text: String) {
        val a = account ?: return
        runCatching { a.findQuote(text) }.onSuccess { quoting = true }.onFailure { notice = it.message ?: "$it" }
    }

    fun bookmarks(r: Reading): List<BookmarkView> =
        runCatching { account?.books()?.firstOrNull { it.id == r.book.id }?.bookmarks }.getOrNull().orEmpty()

    fun savePlace() {
        val a = account ?: return
        val r = reading ?: return
        val (chapter, paragraph) = r.kept
        runCatching { a.setBookPlace(r.open, chapter, paragraph) }
            .onFailure { note = it.message ?: "$it" }
    }

    /** ADR-103, once a second while [r] is open: our other devices read and remove it, too. */
    fun followBook(r: Reading) {
        val a = account ?: return
        if (reading !== r) return
        val (chapter, paragraph) = r.kept
        if (a.followBook(r.open, chapter, paragraph)) {
            r.away = r.open.away()
            return
        }
        closeBook(save = false)
        screen = Screen.Books
        // Not a note: a change of screen takes those away.
        notice = "This book was removed on your other device."
    }

    /** To where another device stopped. */
    fun goThere(r: Reading) {
        val to = r.away ?: return
        r.open.went()
        r.away = null
        jump(r, to.chapter, Spot(to.paragraph.toInt()))
    }

    fun closeBook(save: Boolean = true) {
        if (save) savePlace()
        reading?.open?.let { it.stopSearch(); it.destroy() }
        reading = null
    }

    fun noVoiceOn(on: Boolean) {
        noVoiceOn = on
        prefs.edit().putBoolean("no_voice", on).apply()
        account?.setNoVoice(on)
        changed()
    }

    fun callsOn(on: Boolean) {
        callsOn = on
        prefs.edit().putBoolean("calls", on).apply()
        callChannel(context, on)
        account?.setCalls(on)
        changed()
    }

    fun videoOn(on: Boolean) {
        videoOn = on
        prefs.edit().putBoolean("video", on).apply()
        account?.setVideo(on)
        changed()
    }

    fun camera(id: ULong, on: Boolean) {
        val a = account ?: return
        runCatching { a.setCamera(id, on) }.onFailure { if (on) note = it.message ?: "$it" }
        changed()
    }

    fun showVideo(id: ULong, on: Boolean) { account?.showVideo(id, on); changed() }

    fun startCall(index: UInt, fingerprint: String) {
        val a = account ?: return
        runCatching { a.startCall(index, fingerprint) }.onSuccess { callKeeps() }.onFailure { note = it.message ?: "$it" }
        changed()
    }

    fun answerCall(id: ULong) {
        val a = account ?: return
        runCatching { a.answerCall(id) }.onSuccess { callKeeps() }.onFailure { note = it.message ?: "$it" }
        changed()
    }

    fun hangUp(id: ULong) { account?.hangUp(id); changed() }

    fun muteCall(on: Boolean) { callMuted = on; sound?.mute(on) }

    fun loudCall(on: Boolean) { callLoud = on; sound?.loud(on) }

    /** Pressed on the screen: Android lets the microphone go on in the background only from here. */
    private fun callKeeps() {
        runCatching { CallService.start(context) }.onFailure { note = "the call ends in the background: ${it.message ?: it}" }
    }

    /** Rings, gives a call its sound and takes it back. */
    private fun callSync() {
        val a = account
        val was = call
        val now = a?.call()
        call = now
        val rings = now?.state == CallState.RINGING
        if (now != null) voices.away()
        if (rings && was?.state != CallState.RINGING) ring(context, visible)
        if (!rings && was?.state == CallState.RINGING) quiet(context)
        // Two events at once can go from one call straight to the next.
        if (was != null && now?.id != was.id) {
            sound?.stop()
            sound = null
            callHasSound = false
            // A call of ours has started the service again for itself.
            if (now == null || rings) CallService.stop(context)
        }
        runCatching { a?.callVoice() }.onFailure { note = "the call ended: ${it.message ?: it}" }.getOrNull()?.let { voice ->
            sound?.stop()
            sound = CallSound(context, voice) { why -> main.post { note = "the call ended: $why"; now?.let { hangUp(it.id) } } }.also { it.start() }
            callHasSound = true
            // A new call starts open and at the ear, whatever the last one was.
            callMuted = false
            callLoud = false
            callSmall = false
        }
        // Given once: not before the call shows its video.
        if (now?.video != null) a.callVideo()?.let { pictures ->
            video = CallPictures(context, pictures) { why -> main.post { note = "their video cannot be shown: $why"; now?.let { showVideo(it.id, false) } } }.also { it.start() }
        }
        if (now?.video == null) video = null
        if (now?.video?.shown != true) video?.clear()
        sound?.ear(now?.video?.run { ours || shown } != true)
        // The time counts again from the end of the call.
        if (now == null && was != null && !visible) armLock()
    }

    /** Before the account goes. One that rings may still be answered on another device. */
    private fun callEnd() {
        account?.let { a -> a.call()?.let { if (it.state != CallState.RINGING) a.hangUp(it.id) } }
    }

    /** Announced and looking only while the app can answer: in front, or staying connected. */
    fun nearbySync() {
        val a = account
        // A device linked to another one takes no part (ADR-091).
        val run = a != null && nearbyOn && (visible || stay) && Nearby.allowed(context) && a.isPrimary()
        if (run == (nearby != null)) return
        nearby?.stop()
        nearby = if (run) Nearby(context, a).also { n ->
            runCatching { n.start() }.onFailure { note = "nearby: ${it.message ?: it}" }
        } else null
    }

    fun statusOn(on: Boolean) {
        statusEnabled = on
        prefs.edit().putBoolean("status", on).apply()
        account?.setStatusEnabled(on)
        changed()
    }

    fun receiptsOn(delivered: Boolean, read: Boolean) {
        receipts = delivered
        readReceipts = read
        prefs.edit().putBoolean("receipts", delivered).putBoolean("read_receipts", read).apply()
        account?.setReceipts(delivered, read)
    }

    /** Minutes before the idle lock (ADR-021); plain, so the lock screen has it. */
    var lockMinutes by mutableIntStateOf(prefs.getInt("lock", 5).coerceIn(1, 30))
        private set

    fun nextLock() {
        val at = LOCK_CHOICES.indexOf(lockMinutes)
        lockMinutes = LOCK_CHOICES[if (at < 0) 1 else (at + 1) % LOCK_CHOICES.size]
        prefs.edit().putInt("lock", lockMinutes).apply()
    }

    /** ADR-079: holding the chat list title for 3 seconds wipes like MOVED. */
    var panic by mutableStateOf(prefs.getBoolean("panic", false))
        private set

    fun panicOn(on: Boolean) { panic = on; prefs.edit().putBoolean("panic", on).apply() }

    /** ADR-079: the launcher icon; read from the system, so a wipe keeps it. */
    var disguise by mutableStateOf(Disguise.current(context))
        private set

    fun useDisguise(choice: Disguise) {
        if (choice == disguise) return
        disguise = choice
        Disguise.use(context, choice)
    }

    /** The UnifiedPush endpoint the relay should wake (ADR-012); kept for the next unlock. */
    var push by mutableStateOf(prefs.getString("push", null))
        private set
    /** An incognito invite that became ready (ADR-023); the invite panel takes it. */
    var readyInvite by mutableStateOf<String?>(null)
    /** UnifiedPush instances registered in this process: every queue has one, and contacts add more. */
    private val registered = mutableSetOf<String>()

    /** `instance` is one queue's: "default" is the main invite queue, else an
     *  incognito identity's or a contact's (ADR-014, ADR-023). */
    fun pushEndpoint(instance: String, url: String?) {
        if (instance == INSTANCE_DEFAULT) {
            push = url
            prefs.edit().putString("push", url).apply()
        }
        account?.setPush(instance, url)
    }

    /** Wake-ups off for every identity. */
    fun stopPush() {
        for (instance in account?.pushInstances() ?: listOf(INSTANCE_DEFAULT)) {
            UnifiedPush.unregister(context, instance)
            pushEndpoint(instance, null)
        }
        registered.clear()
    }

    /** With wake-ups on, every queue gets its own endpoint; a shared one would
     *  let the relay link them (ADR-023). New contacts bring new queues. */
    fun syncPush() {
        val a = account ?: return
        if (push == null) return
        for (instance in a.pushInstances()) if (registered.add(instance)) UnifiedPush.register(context, instance)
    }

    /** A wake-up from the push server: a message waits on the relay, which holds
     *  no connection of this identity. An unlocked account dials it again (ADR-012). */
    fun woken(instance: String) {
        // Wiped: no push any more, and no "New message" from a stale endpoint.
        if (push == null) return
        account?.woken(instance)
        // Unlocked, the message itself alerts once it is read, and a muted chat
        // stays quiet; locked, nothing can tell which chat it is for.
        if (account == null) {
            context.getSystemService(android.app.NotificationManager::class.java)
                .notify(ID_MESSAGE, notification(context, CHANNEL_MESSAGES, "New message"))
        }
    }

    fun notifyOn(on: Boolean) { notify = on; prefs.edit().putBoolean("notify", on).apply() }

    fun stayOn(on: Boolean) {
        stay = on
        prefs.edit().putBoolean("stay", on).apply()
        keepResume()
        link()
        nearbySync()
    }

    /** ADR-083: the resume blob exists only while an account is open in
     *  "stay connected"; call after anything that may change the file key. */
    fun keepResume() {
        val a = account
        // On the caller's thread: a save that lands after lock() would undo the lock.
        if (a != null && stay) resume.save(a.resumeBlob()) else resume.delete()
    }

    /** The service runs while an account is open and the user asked to stay connected. */
    private fun link() {
        if (account != null && stay) ConnectionService.start(context) else ConnectionService.stop(context)
    }

    // Runs as long as the process does, with or without a screen.
    private val idleCheck = object : Runnable {
        override fun run() { lockIfIdle(); silenceSync(); main.postDelayed(this, 10_000) }
    }

    /** Plain, like the TUI's settings.json, so the lock screen has it before the password. */
    fun useTheme(name: String) {
        Tc.use(name)
        prefs.edit().putString("theme", name).apply()
    }

    fun useLook(name: String) {
        Tc.useLook(name)
        prefs.edit().putString("look", name).apply()
    }

    init {
        Tc.use(prefs.getString("theme", DEFAULT_THEME) ?: DEFAULT_THEME)
        prefs.getString("look", null)?.let { Tc.useLook(it) }
        channels(context)
        main.postDelayed(idleCheck, 10_000)
    }

    override fun onEvent(event: Event) = main.post {
        when (event) {
            is Event.Note -> note = event.text
            is Event.Notice -> notice = event.text
            is Event.WipeAnyway -> { leaving = false; wipeAnyway = event.why }
            is Event.Wiped -> wiped(event.note)
            is Event.Alert -> alert(event.index)
            is Event.GroupAlert -> alert(null, event.index, event.inView)
            is Event.Invite -> { readyInvite = event.text; syncPush() }
            is Event.Reminder -> reminded(event.at)
            is Event.BookAgain -> { note = "added to Books: ${event.title}"; bookAgain = event }
        }
    }.let {}

    override fun onChange() = main.post { version++; syncPush(); silenceSync(); armReminder(); nearbySync(); callSync(); voiceSync() }.let {}

    /** PLAN Q4: when the reminders come due, kept plain like the lock time, so a
     *  locked app can ring each in turn. Times only: never which chat or what. */
    private fun armReminder() {
        val a = account ?: return
        keepReminders(a.reminders().map { it.toLong() })
    }

    private fun keepReminders(at: List<Long>) {
        val list = at.joinToString(",")
        if (list != prefs.getString("reminders", "")) prefs.edit().putString("reminders", list).apply()
        armAlarm()
    }

    /** One alarm for both: the soonest reminder, or the next look at "If I go silent". */
    private fun armAlarm() {
        val reminder = prefs.getString("reminders", "").orEmpty().substringBefore(',').toULongOrNull()
        val silence = silenceDue().takeIf { it != 0L }?.let { app.termchat.engine.silenceAlarm(it.toULong(), unixNow().toULong()) }
        ReminderAlarm.arm(context, listOfNotNull(reminder, silence).minOrNull())
    }

    // ADR-106: "If I go silent".
    /** The time ran out: any sign of life stops the message, or the warning on another device. */
    var silenceLate by mutableStateOf(false)
        private set
    /** A sign was given since; the keeper, if another device, may not have heard it yet. */
    var silenceHere by mutableStateOf(false)
        private set
    /** "Your message went out" was put off until the next unlock. */
    var silencePutOff by mutableStateOf(false)
    /** When the warning is said again; -1 after a start: one of an earlier process may still show. */
    private var silenceNext = -1L
    private var hereAt = 0L

    private fun unixNow() = System.currentTimeMillis() / 1000

    /** When the warning starts, 0: off. A locked app has it from before it locked. */
    private fun silenceDue(): Long = account.let { a -> if (a == null) prefs.getLong("silence_due", 0) else a.silenceDue()?.toLong() ?: 0L }

    /** A touch or a key: the person is here. Never for what the app does by itself. */
    fun here() {
        val now = SystemClock.elapsedRealtime()
        if ((!silenceLate || silenceHere) && now - hereAt < 10_000) return
        val a = account ?: return
        hereAt = now
        a.personHere()
        silenceHere = true
        silenceSync()
    }

    /** Warns when the time ran out, whatever the setting for new messages says: this was asked for. */
    private fun silenceSync() {
        val due = silenceDue()
        val saved = prefs.getLong("silence_due", 0)
        // Kept plain, like the reminders: a time only. Not at every touch.
        val moved = (due == 0L) != (saved == 0L) || kotlin.math.abs(due - saved) >= 600
        if (moved) prefs.edit().apply { if (due == 0L) remove("silence_due") else putLong("silence_due", due) }.apply()
        val now = unixNow()
        silenceLate = due != 0L && now >= due
        if (!silenceLate) silenceHere = false
        val nm = context.getSystemService(android.app.NotificationManager::class.java)
        val ring = silenceLate && now >= silenceNext
        if (ring) {
            silenceNext = app.termchat.engine.silenceAlarm(due.toULong(), now.toULong()).toLong()
            nm.notify(ID_SILENCE, notification(context, CHANNEL_MESSAGES, "Open termchat.app"))
            // Time to reach the relay, to hear a sign that waits there, and to send. Here, not at
            // the alarm: a phone awake for a moment gets here first and moves the alarm on.
            if (account?.silenceKeeps() == true) {
                context.getSystemService(android.os.PowerManager::class.java)
                    .newWakeLock(android.os.PowerManager.PARTIAL_WAKE_LOCK, "termchat:silence").acquire(120_000)
            }
        } else if (!silenceLate && silenceNext != 0L) {
            silenceNext = 0
            nm.cancel(ID_SILENCE)
        }
        if (moved || ring) armAlarm()
    }

    /** The alarm went off. Unlocked, the engine rings what is due. Locked, nothing can
     *  tell which chat: "Reminder" for what is due, then the alarm for the next. */
    fun alarm() {
        silenceSync()
        account?.let { return it.due() }
        val saved = prefs.getString("reminders", "").orEmpty().split(',').mapNotNull { it.toULongOrNull() }
        val step = app.termchat.engine.lockedAlarm(saved, prefs.getLong("reminded_until", 0).toULong(), (System.currentTimeMillis() / 1000).toULong())
        // At the unlock the engine rings these again: they were said already.
        prefs.edit().putLong("reminded_until", step.rungUntil.toLong()).apply()
        if (step.ring) ring()
        keepReminders(step.later.map { it.toLong() })
    }

    /** A reminder due at [at] came due in the engine; one said while locked is not again. */
    fun reminded(at: ULong) {
        if (app.termchat.engine.reminderUnsaid(at, prefs.getLong("reminded_until", 0).toULong())) ring()
    }

    /** "Reminder", nothing else: the text waits in the chat, over the input. Muted or not. */
    private fun ring() {
        if (!notify) return
        context.getSystemService(android.app.NotificationManager::class.java)
            .notify(ID_REMINDER, notification(context, CHANNEL_MESSAGES, "Reminder"))
    }

    /** Runs [work] off the main thread (Argon2 takes about a second), then [done] on it. */
    fun <T> slow(work: () -> T, done: (Result<T>) -> Unit) {
        busy = true
        thread {
            val result = runCatching(work)
            main.post { busy = false; done(result) }
        }
    }

    fun opened(a: Account) {
        account = a
        silencePutOff = false
        a.setReceipts(receipts, readReceipts)
        a.setStatusEnabled(statusEnabled)
        a.setNearby(nearbyOn)
        a.setCarry(carryOn)
        a.setCalls(callsOn)
        a.setVideo(videoOn)
        a.setNoVoice(noVoiceOn)
        nearbySync()
        if (a.push() != push) a.setPush(INSTANCE_DEFAULT, push)
        syncPush()
        lastInput = SystemClock.elapsedRealtime()
        screen = Screen.Chats
        keepResume()
        link()
        seen()
    }

    /** "New message", nothing else, and only when the chat is not in front of the user. */
    private fun alert(index: UInt?, group: UInt? = null, inView: Boolean = true) {
        val open = (screen as? Screen.Chat)?.index
        val openGroup = (screen as? Screen.Group)?.index
        // ADR-074: another channel of the open group still alerts.
        val inFront = if (group != null) openGroup == group && inView else open != null && open == index
        if (!notify || (visible && inFront && !callFull)) return
        context.getSystemService(android.app.NotificationManager::class.java)
            .notify(ID_MESSAGE, notification(context, CHANNEL_MESSAGES, "New message"))
    }

    /** Back in front of an unlocked app: the chats show what arrived, the alert has done its job. */
    fun seen() {
        if (account != null) context.getSystemService(android.app.NotificationManager::class.java).cancel(ID_MESSAGE)
    }

    /** A half-typed thread answer is message text: it goes with the keys. */
    private fun dropThreadDraft() {
        threadDraft = ""
        threadDraftKey = ""
        threadEdit = null
    }

    private fun nearbyEnd() { nearby?.stop(); nearby = null }

    /** ADR-101: the notes into a new folder in [tree]; a failure leaves nothing of it, or says so. */
    fun saveNotes(tree: Uri) {
        val a = account ?: return
        val before = wipes
        thread {
            val done = runCatching {
                val export = a.exportNotes()
                val resolver = context.contentResolver
                val parent = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))
                // A taken name gets a number from the system: nothing is overwritten.
                val folder = DocumentsContract.createDocument(resolver, parent, DocumentsContract.Document.MIME_TYPE_DIR, export.folder) ?: error("cannot make a folder there")
                // As the system named it, for the person to find.
                val place = placeOf(folder)
                val made = mutableListOf<Uri>()
                try {
                    export.files.forEach { file ->
                        val uri = DocumentsContract.createDocument(resolver, folder, "text/markdown", file.name) ?: error("cannot save there")
                        made += uri
                        (resolver.openOutputStream(uri) ?: error("cannot save there")).use { it.write(file.text.toByteArray()) }
                    }
                } catch (e: Exception) {
                    // One by one: a provider may refuse to delete a folder that is not empty.
                    val gone = (made + folder).map { runCatching { DocumentsContract.deleteDocument(resolver, it) }.getOrDefault(false) }
                    if (gone.last()) throw e
                    error("${e.message ?: "$e"}. Notes that are not encrypted may be left in $place: delete it.")
                }
                "Notes exported: ${export.files.size}, to $place. Not encrypted."
            }
            main.post {
                // After a wipe nothing here tells that the app was used.
                if (wipes != before) return@post
                note = done.getOrElse { it.message ?: "$it" }
                changed()
            }
        }
    }

    /** Who waits for the system's "new file" dialog; it holds an open account. */
    var newFile: ((Uri?) -> Unit)? = null

    fun newFilePicked(uri: Uri?) {
        val picked = newFile
        newFile = null
        if (picked != null) return picked(uri)
        uri ?: return
        // The app locked, or was closed: the system has made the file already.
        // Only an empty one goes: the person may have picked a file of theirs.
        thread {
            runCatching {
                val empty = context.contentResolver.openInputStream(uri)!!.use { it.read() } == -1
                if (empty) DocumentsContract.deleteDocument(context.contentResolver, uri)
            }
        }
        // After a wipe nothing here tells that the app was used.
        if (wipes == 0) notice = "Nothing was saved: the app locked first. Unlock it and save again."
    }

    /** Saves and drops every key and message from memory. */
    fun lock() {
        newFile = null
        // ADR-083: a lock always locks, a restart after it asks.
        resume.delete()
        bookAgain = null
        quoting = false
        // Text of a book; what another app shared waits for the unlock.
        if (share?.book == true) share = null
        closeBook()
        nearbyEnd()
        callEnd()
        voices.end()
        account?.destroy()
        account = null
        callSync()
        dropThreadDraft()
        screen = Screen.Start
        notice = null
        leaving = false
        link()
    }

    /** Into the background: without "stay connected", an alarm locks the frozen app when the time is up (ADR-022). */
    fun armLock() {
        if (account != null && !stay) LockAlarm.arm(context, lastInput + lockMinutes * 60_000L)
    }

    /** Input. A touch after the time is up locks first: it must not undo a lock that is due. */
    fun touch() {
        lockIfIdle()
        lastInput = SystemClock.elapsedRealtime()
    }

    /** A clock on the screen moved on: nobody did that (ADR-106). */
    fun redraw() { version++ }

    /** After the user changed something: the engine only reports the relay's changes.
     *  A sign of life too: what a screen reader presses comes without a touch. */
    fun changed() { here(); version++; armReminder(); callSync(); voiceSync() }

    private fun voiceSync() { account?.let(voices::check) }

    /** [lockMinutes] without a touch lock it, on screen or in the background (ADR-011, ADR-021),
     *  unless it is in the background and the user asked to stay connected (ADR-012). */
    fun lockIfIdle() {
        // Whoever talks or listens is there, without a touch (ADR-098, ADR-099).
        if (call?.state == CallState.TALKING || voices.busy) lastInput = SystemClock.elapsedRealtime()
        if (account != null && (visible || !stay) && SystemClock.elapsedRealtime() - lastInput >= lockMinutes * 60_000L) lock()
    }

    /** The state file is gone: SAF backups we know of go too (ADR-003, ADR-011). */
    fun wiped(note: String) {
        // The engine already asks for this through FFI; repeat it here because
        // cryptographic erasure must not depend on one callback path (ADR-070).
        stateWrapper.delete()
        resume.delete()
        eraseBackups()
        closeBook(save = false)
        nearbyEnd()
        callEnd()
        voices.end()
        account?.destroy()
        account = null
        callSync()
        callChannel(context, false)
        dropThreadDraft()
        // A pending share or one still importing must not outlive the account
        // (audit 2026-12-07, finding 8).
        share = null
        quoting = false
        shareSeq++
        leaving = false
        wipeAnyway = null
        wipedNote = note
        newFile = null
        wipes++
        screen = Screen.Start
        context.cacheDir.deleteRecursively()
        // Gone, not emptied: an empty settings file still says termchat was used.
        prefs.edit().clear().commit()
        context.deleteSharedPreferences("settings")
        Tc.use(DEFAULT_THEME)
        showFormatting = true
        notify = false
        stay = false
        lockMinutes = 5
        panic = false
        // Audit 2026-12-14 #3: nothing of the old account may stay on screen
        // or in memory: a duress unlock must look like a fresh install.
        receipts = true
        readReceipts = false
        statusEnabled = false
        nearbyOn = false
        carryOn = false
        callsOn = false
        voiceOn = false
        noVoiceOn = false
        volumeTurns = false
        aiContactsOn = false
        aiForm = false
        picking = null
        readyInvite = null
        foldedGroups.clear()
        groupChannel.clear()
        // Audit 2026-12-21 C5, Codex 3: every instance the connector stored
        // goes, even after a cold start that never filled `registered`, or a
        // contact's message still wakes a wiped phone.
        UnifiedPush.removeDistributor(context)
        registered.clear()
        context.getSystemService(android.app.NotificationManager::class.java).run {
            cancel(ID_MESSAGE)
            cancel(ID_REMINDER)
            cancel(ID_SILENCE)
        }
        LockAlarm.disarm(context)
        ReminderAlarm.arm(context, null)
        silenceLate = false
        silenceHere = false
        silenceNext = -1
        silencePutOff = false
        push = null
        link()
    }

    // Backups written or restored through the Storage Access Framework. The
    // engine erases files by path; a content URI can only be deleted, and only
    // from here. Kept beside the state, plain, like the engine's own list.
    private val safList get() = File(dir, "backups-saf")

    /** `id uri` per line: [id] is the backup's own (`backupId`), so a wipe
     *  erases only that copy, never what replaced it at the same URI. */
    fun rememberBackup(uri: Uri, id: ByteArray) {
        val line = b64(id) + " " + uri
        val known = safList.takeIf { it.exists() }?.readLines().orEmpty()
        if (line !in known) safList.appendText(line + "\n")
    }

    private fun b64(b: ByteArray) = Base64.encodeToString(b, Base64.NO_WRAP)

    /** The id of the document at [uri], from its first bytes: the header is enough. */
    fun idAt(uri: Uri): ByteArray? = runCatching { readId(uri) }.getOrNull()

    private fun readId(uri: Uri): ByteArray? =
        context.contentResolver.openInputStream(uri)?.use { s ->
            val head = ByteArray(4096)
            var n = 0
            while (n < head.size) {
                val r = s.read(head, n, head.size - n)
                if (r < 0) break
                n += r
            }
            backupId(head.copyOf(n))
        }

    fun eraseBackup(uri: Uri) {
        runCatching { DocumentsContract.deleteDocument(context.contentResolver, uri) }
    }

    /** The listed backups a wipe erases. Only the copies we wrote (Codex review
     *  2026-12-05, 1). A line from before 0.56 has no id and counts as it did
     *  then. One by one: a slow cloud must not hold up those before it. */
    private fun foundBackups(): Sequence<Uri> =
        safList.takeIf { it.exists() }?.readLines().orEmpty().asSequence().mapNotNull { line ->
            val parts = line.split(' ', limit = 2)
            val uri = Uri.parse(parts.last())
            uri.takeIf { parts.size == 1 || idAt(uri)?.let { b64(it) } == parts[0] }
        }

    /** ADR-093: the backups `MOVED` would erase, and where those are that could
     *  not be checked. Off the main thread: a cloud may take its time. */
    fun backupsForMoved(): Pair<List<Pair<Uri, String>>, List<String>> {
        val found = mutableListOf<Pair<Uri, String>>()
        val unsure = mutableListOf<String>()
        for (line in safList.takeIf { it.exists() }?.readLines().orEmpty()) {
            val parts = line.split(' ', limit = 2)
            val uri = Uri.parse(parts.last())
            try {
                if (parts.size == 1 || readId(uri)?.let { b64(it) } == parts[0]) found += uri to placeOf(uri)
            } catch (_: java.io.FileNotFoundException) {
                // Gone, or moved away.
            } catch (_: SecurityException) {
                // The same, as some providers say it.
            } catch (_: Exception) {
                unsure += placeOf(uri)
            }
        }
        return found to unsure
    }

    /** A document's name and whose it is, for people. */
    private fun placeOf(uri: Uri): String {
        val name = runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { if (it.moveToFirst()) it.getString(0) else null }
        }.getOrNull() ?: uri.lastPathSegment
        val pm = context.packageManager
        val place = uri.authority?.let { pm.resolveContentProvider(it, 0)?.loadLabel(pm) ?: it }
        return "$name ($place)"
    }

    private fun eraseBackups() {
        val list = safList.takeIf { it.exists() } ?: return
        for (uri in foundBackups()) eraseBackup(uri)
        // Overwritten first, like the engine's own files.
        list.writeBytes(ByteArray(list.length().toInt()))
        list.delete()
    }

    /** ADR-093: only [erase] stays listed, so the wipe that follows spares any
     *  other backup, also one that turns up after the question. */
    fun eraseOnly(erase: List<Uri>) {
        val list = safList.takeIf { it.exists() } ?: return
        val kept = list.readLines().filter { Uri.parse(it.split(' ', limit = 2).last()) in erase }
        list.writeText(kept.joinToString("") { it + "\n" })
    }
}
