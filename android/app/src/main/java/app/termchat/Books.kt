package app.termchat

import android.graphics.Bitmap
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.termchat.engine.BookParagraph
import app.termchat.engine.BookView
import app.termchat.engine.OpenBook
import app.termchat.engine.PlaceView
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** ADR-102: the books on this phone, and adding one. */
@Composable
fun Books(m: Model) {
    val a = m.account ?: return
    val context = LocalContext.current
    val list = remember(m.version) { runCatching { a.books() } }
    val elsewhere = remember(m.version) { a.booksElsewhere() }
    val sync = remember(m.version) { a.booksSync() }
    val getting = remember(m.version) { a.gettingBook() }
    var removing by remember { mutableStateOf<BookView?>(null) }
    var everywhere by remember { mutableStateOf<BookView?>(null) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri ?: return@rememberLauncherForActivityResult
        m.addBook { decoder ->
            val bytes = readDocument(context, uri).second
            try { a.addBook(bytes, decoder) } finally { bytes.fill(0) }
        }
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            IconTap("back", "Back to chats") { m.screen = Screen.Chats }
            Text("Books", style = Tc.name)
        }
        Line()
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            // Read again on every change: the engine says when the percent moves.
            val percent = remember(m.version) { a.bookPercent() }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (percent != null) {
                    Text("Adding a book… $percent%", style = Tc.mono)
                    Flat("Stop", color = Tc.dim) { a.stopBook(); m.note = "the book was not added"; m.changed() }
                } else {
                    // The system knows no type for FB2: the engine looks at the file.
                    Flat("Add book", enabled = !m.busy) { pick.launch(arrayOf("*/*")) }
                }
            }
            if (m.note.isNotEmpty()) Text(m.note, style = Tc.small.copy(color = Tc.warn))
            Text("FB2, .fb2.zip or EPUB, up to 25 MiB. A book is copied here, encrypted. Its file stays where it was: deleting it is up to you.", style = Tc.small)
            if (!a.isPrimary()) Text("Books on this device are not in the backup: the main device makes it.", style = Tc.small)
            list.exceptionOrNull()?.let { Text(it.message ?: "$it", style = Tc.small.copy(color = Tc.danger)) }
            if (getting != null) Text("A book is on its way: keep termchat.app open on both devices.", style = Tc.small)
            if (list.getOrNull()?.isEmpty() == true && elsewhere.isEmpty()) Text("No books yet.", style = Tc.mono.dim)
        }
        // ADR-103: only with a device to sync with.
        if (sync != null) MenuRow(
            "Sync with my devices: ${if (sync) "on" else "off"}",
            "The list, places and bookmarks go by themselves, a book when you get it.",
        ) { m.bookSlow { it.setBooksSync(!sync) } }
        val order = remember(m.version) { a.bookOrder() }
        if (list.getOrDefault(emptyList()).size + elsewhere.size > 1) MenuRow("Order: $order", "") { m.bookDo { it.nextBookOrder() } }
        LazyColumn {
            itemsIndexed(list.getOrDefault(emptyList()), key = { _, b -> b.id }) { _, b ->
                Row(
                    Modifier.fillMaxWidth().clickable(enabled = !m.busy) { m.openBook(b.id) }.padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(b.title, style = Tc.mono, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        if (b.author.isNotEmpty()) Text(b.author, style = Tc.small, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    IconTap("close", "Remove ${b.title}", Tc.dim) { removing = b }
                }
                Line()
            }
            itemsIndexed(elsewhere, key = { _, b -> "elsewhere " + b.id }) { _, b ->
                Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(b.title, style = Tc.mono.dim, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        val percent = getting?.takeIf { it.id == b.id }?.let { " · ${it.percent}%" } ?: ""
                        Text("${b.mib} MiB, on another device$percent", style = Tc.small)
                    }
                    if (getting?.id == b.id) Flat("Stop", color = Tc.dim) { m.bookDo { it.stopGetting() } }
                    else Flat("Get", enabled = getting == null) { m.bookDo { it.getBook(b.id) } }
                    IconTap("close", "Remove ${b.title}", Tc.dim) { everywhere = b }
                }
                Line()
            }
        }
    }
    removing?.let { b ->
        val here = { removing = null; m.bookSlow { it.removeBook(b.id, false) } }
        if (sync != true) {
            Confirm(m, "Remove this book?", "${b.title}\n\nIts text, place and bookmarks are erased from this device.", "Remove", { removing = null }, here)
        } else AlertDialog(
            onDismissRequest = { removing = null },
            containerColor = Tc.surface,
            shape = corner,
            title = { Text("Remove this book?", style = Tc.name) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(b.title, style = Tc.mono, maxLines = 3, overflow = TextOverflow.Ellipsis)
                    if (b.elsewhere) Text("Removed from this device, it stays on your other one.", style = Tc.small)
                    Flat("Remove from this device", color = Tc.danger) { here() }
                    Flat("Remove everywhere", color = Tc.danger) { removing = null; everywhere = b }
                }
            },
            confirmButton = { Flat("Cancel", color = Tc.dim) { removing = null } },
        )
    }
    // ADR-104: only a copy added now has footnotes.
    m.bookAgain?.let { again ->
        val close = { m.bookAgain = null }
        AlertDialog(
            onDismissRequest = close,
            containerColor = Tc.surface,
            shape = corner,
            title = { Text("You had this book", style = Tc.name) },
            text = { Text("${again.title}\n\nReplace the copy that was here? Its place and bookmarks move to the new one${if (sync == true) ", on all your devices" else ""}.", style = Tc.mono) },
            confirmButton = { Flat("Replace") { close(); m.replaceBook(again) } },
            dismissButton = { Flat("Keep both", color = Tc.dim, onClick = close) },
        )
    }
    everywhere?.let { b ->
        Confirm(m, "Remove everywhere?", "${b.title}\n\nErased from ALL your devices that sync books, with its place and bookmarks.", "Remove", { everywhere = null }) {
            m.bookSlow { it.removeBook(b.id, true) }
        }
    }
}

/** Books goes off and there are some: erase or keep? */
@Composable
internal fun BooksOff(m: Model, close: () -> Unit) {
    val off = { erase: Boolean ->
        close()
        m.booksOn(false, erase)
    }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Turn off Books", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Erase your books, or keep them for when you turn Books on again? Kept books stay encrypted on this device and in new backups.", style = Tc.mono)
                Flat("Keep") { off(false) }
                Flat("Erase books", color = Tc.danger) { off(true) }
            }
        },
        confirmButton = { Flat("Cancel", color = Tc.dim, onClick = close) },
    )
}
