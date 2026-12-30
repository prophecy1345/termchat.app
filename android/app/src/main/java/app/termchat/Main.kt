package app.termchat

import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.net.Uri
import android.os.Bundle
import android.view.KeyEvent
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class Main : ComponentActivity() {
    private lateinit var model: Model

    // The system's dialog answers the activity, not the screen that asked: a
    // lock meanwhile ends that screen (audit 2026-12-24, before 0.95.0, 8).
    private val newFiles = listOf("application/octet-stream", "text/plain").associateWith { mime ->
        registerForActivityResult(ActivityResultContracts.CreateDocument(mime)) { model.newFilePicked(it) }
    }

    private val folder = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { model.newFilePicked(it) }

    /** The same for a folder (ADR-101). */
    fun pickFolder(picked: (Uri?) -> Unit) {
        model.newFile = picked
        folder.launch(null)
    }

    /** Asks where a new file goes; [picked] gets the answer unless the app locks first. */
    fun newFile(mime: String, name: String, picked: (Uri?) -> Unit) {
        model.newFile = picked
        newFiles.getValue(mime).launch(name)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // No screenshots, no preview in the recent apps list (ADR-011). Debug
        // builds, never shipped, allow them so the UI can be checked.
        if (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) {
            window.setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE)
        }
        model = (application as TermchatApp).model
        takeShare(intent)
        setContent { TermchatTheme { NoLearning { Surface(Modifier.fillMaxSize()) { Root(model) } } } }
    }

    /** ADR-104: up is a page back, down a page on. A held key turns one page. */
    @SuppressLint("RestrictedApi") // Lint takes the method of Activity for one of androidx.
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN) model.here()
        val by = when (event.keyCode) {
            KeyEvent.KEYCODE_VOLUME_UP -> -1
            KeyEvent.KEYCODE_VOLUME_DOWN -> 1
            else -> return super.dispatchKeyEvent(event)
        }
        val r = model.volumePage() ?: return super.dispatchKeyEvent(event)
        if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
            model.touch()
            // The lock may have been due.
            if (model.reading === r) model.turn(r, by)
        }
        return true
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        takeShare(intent)
    }

    /** Text or one file from another app's share sheet; nothing is sent until a chat is picked. */
    private fun takeShare(intent: Intent?) {
        if (intent?.action != Intent.ACTION_SEND) return
        val text = intent.getStringExtra(Intent.EXTRA_TEXT)?.takeIf { it.isNotBlank() }
        @Suppress("DEPRECATION")
        val uri = intent.getParcelableExtra<android.net.Uri>(Intent.EXTRA_STREAM)
        // Handled once: a rotation must not bring the same share back.
        intent.action = null
        // Audit G7: the latest share wins, in any activity of the app; a
        // slower earlier one is dropped (`shareSeq` lives in the shared model).
        val seq = ++model.shareSeq
        if (uri == null) {
            model.share = text?.let { Share(it, null, null) }
            model.note = ""
            return
        }
        // The earlier choice goes at once: a failed import never leaves it
        // there to send (audit 2026-11-30e, 4).
        model.share = null
        model.note = "reading the shared file…"
        // Audit 2026-11-30 F8: a cloud provider may take long; not on the main thread.
        lifecycleScope.launch {
            val read = withContext(Dispatchers.IO) { runCatching { readDocument(this@Main, uri).let { (name, bytes) -> Share(null, name, bytes, tellsPlace(bytes)) } } }
            if (seq != model.shareSeq) return@launch
            read.onSuccess { model.share = it; model.note = "" }
                .onFailure { model.note = it.message ?: "this file cannot be shared" }
        }
    }

    override fun onPause() {
        super.onPause()
        // Android may end the app from here on without a word; onStop comes a second later.
        model.savePlace()
    }

    override fun onStop() {
        super.onStop()
        model.visible = false
        model.voices.away()
        model.nearbySync()
        model.armLock()
    }

    override fun onStart() {
        super.onStart()
        LockAlarm.disarm(this)
        // Before anything shows or a touch can reset the time: the periodic
        // check stops while the phone sleeps. Stay connected: time in the
        // background does not count (ADR-012); otherwise it does (ADR-011).
        if (model.stay) model.touch() else model.lockIfIdle()
        model.visible = true
        model.nearbySync()
        model.account?.reconnect()
        model.seen()
    }
}

/** The system's dialog for a new file: call it with a name. */
@Composable
internal fun rememberNewFile(mime: String, picked: (Uri?) -> Unit): (String) -> Unit {
    val activity = LocalActivity.current as Main
    val now by rememberUpdatedState(picked)
    return { name -> activity.newFile(mime, name) { now(it) } }
}

@Composable
private fun Root(m: Model) {
    BackHandler(enabled = m.screen != Screen.Chats && m.screen != Screen.Start) {
        m.screen = if (m.screen == Screen.Book) Screen.Books else Screen.Chats
    }
    // ADR-102: leaving the book closes it.
    LaunchedEffect(m.screen) { if (m.screen != Screen.Book) m.closeBook() }
    // Instead of the chat, not over it: one that nobody sees must not count as read.
    if (m.callFull) CallScreen(m) { m.callSmall = true } else Box(
        Modifier.fillMaxSize().safeDrawingPadding().imePadding().pointerInput(Unit) {
            awaitPointerEventScope { while (true) { awaitPointerEvent(); m.touch(); m.here() } }
        },
    ) {
        Column {
        CallBar(m)
        VoiceKeepsScreen(m)
        Box(Modifier.weight(1f)) {
        when (val s = m.screen) {
            Screen.Start -> Start(m)
            Screen.Chats -> Chats(m)
            Screen.Search -> SearchAll(m)
            is Screen.Chat -> Chat(m, s.index, s.ask, s.target)
            is Screen.Group -> Group(m, s.index, s.target)
            is Screen.Thread -> ThreadScreen(m, s)
            Screen.Invite -> Invite(m)
            Screen.Add -> Add(m)
            is Screen.Settings -> Settings(m, s.tab)
            Screen.News -> News(m)
            Screen.Bridges -> Bridges(m)
            Screen.Devices -> Devices(m)
            Screen.LinkCode -> LinkCode(m)
            Screen.Books -> Books(m)
            Screen.Book -> ReadBook(m)
        }
        }
        }
    }
    // Shared from another app: pick where it goes once the identity is open.
    if (m.share != null && m.account != null && m.screen != Screen.Start) ShareTo(m)
    if (m.quoting) QuoteSearch(m)
    if (m.picking != null && m.account != null) IconPicker(m)
    // A note belongs to the screen it was said on: leaving it ends the note,
    // so one from a chat does not linger over the list.
    var noteScreen by remember { mutableStateOf(m.screen) }
    if (noteScreen != m.screen) {
        noteScreen = m.screen
        m.note = ""
    }
    // A note is news, not a state: it goes after a while.
    LaunchedEffect(m.note) {
        if (m.note.isNotEmpty()) {
            delay(6000)
            m.note = ""
        }
    }
    // ADR-028: a device waiting for the fingerprint check asks over any screen.
    @Suppress("UNUSED_EXPRESSION") m.version
    m.account?.let { a ->
        SilenceNews(m, a)
        a.pendingLink()?.let { i ->
            AlertDialog(
                onDismissRequest = {},
                containerColor = Tc.surface,
                shape = corner,
                title = { Text("Link a device", style = Tc.name) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (a.linkWaiting(i)) {
                            // Our answer is still on its way: the other screen has nothing to compare yet.
                            Text("Reaching the new device… Its screen shows the fingerprint in a moment (through Tor this takes up to half a minute). Then compare.", style = Tc.mono)
                        } else {
                            Text("Both screens show this fingerprint. Go on only if they are the same: someone who copied the link code would show another one.", style = Tc.mono)
                            Text(a.linkFingerprint(), style = Tc.name.copy(color = Tc.lime))
                        }
                    }
                },
                confirmButton = { Flat("The same", enabled = !a.linkWaiting(i)) { a.confirmLink(i); m.note = "confirmed: linking finishes when the other screen agrees"; m.changed() } },
                dismissButton = { Flat("Cancel", color = Tc.dim) { a.cancelLink(i); m.note = "linking cancelled"; m.changed() } },
            )
        }
    }
    m.notice?.let { Dialog(it, "OK") { m.notice = null } }
    m.wipeAnyway?.let {
        AlertDialog(
            onDismissRequest = { m.wipeAnyway = null },
            containerColor = Tc.surface,
        shape = corner,
            title = { Text("Wipe without telling your contacts?", style = Tc.name) },
            text = { Text(it, style = Tc.mono) },
            confirmButton = { Flat("Wipe anyway", color = Tc.danger) { m.wipeAnyway = null; m.account?.wipeNow() } },
            dismissButton = { Flat("Cancel", color = Tc.dim) { m.wipeAnyway = null } },
        )
    }
    if (m.leaving) Dialog("Telling your contacts and the relay…", null) {}
}

@Composable
internal fun Dialog(text: String, ok: String?, close: () -> Unit) = AlertDialog(
    onDismissRequest = { if (ok != null) close() },
    containerColor = Tc.surface,
        shape = corner,
    text = { Text(text, style = Tc.mono) },
    confirmButton = { if (ok != null) Flat(ok, onClick = close) },
)
