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

/** A chapter on screen; the list's first paragraph is the place in the book. */
class Page(val chapter: UInt, val paragraphs: List<BookParagraph>, at: UInt) {
    val list = LazyListState(at.toInt().coerceIn(0, maxOf(paragraphs.size - 1, 0)))

    /** The first paragraph in view: past the last one are only buttons. */
    val at get() = list.firstVisibleItemIndex.coerceAtMost(maxOf(paragraphs.size - 1, 0)).toUInt()
}

/** ADR-102: the open book. [open] holds the file key: [Model.closeBook] frees it. */
class Reading(val book: BookView, val open: OpenBook, val chapters: List<String>, first: Page) {
    var page by mutableStateOf(first)

    /** ADR-103: where another device stopped, while this is open. */
    var away by mutableStateOf<PlaceView?>(null)
}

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

private enum class Marks { Contents, Bookmarks }

@Composable
fun ReadBook(m: Model) {
    val a = m.account ?: return
    val r = m.reading
    if (r == null) {
        // The system ended the app meanwhile, or the book did not open.
        LaunchedEffect(Unit) { m.screen = Screen.Books }
        return
    }
    LaunchedEffect(r) {
        while (true) {
            delay(1000)
            m.followBook(r)
        }
    }
    val look = remember(m.version) { a.bookLook() }
    val page = r.page
    var menu by remember { mutableStateOf(false) }
    var marks by remember(r) { mutableStateOf<Marks?>(null) }
    BackHandler(enabled = marks != null) { marks = null }
    val back = look.back?.let { Color(0xFF000000 or it.toLong()) } ?: Tc.bg
    val ink = look.text?.let { Color(0xFF000000 or it.toLong()) } ?: Tc.text
    val go = { chapter: UInt, paragraph: UInt -> marks = null; m.turnTo(r, chapter, paragraph) }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            IconTap("back", "Close book") { if (marks != null) marks = null else m.screen = Screen.Books }
            Column(Modifier.weight(1f).padding(horizontal = 8.dp)) {
                Text(r.book.title, style = Tc.mono, maxLines = 1, overflow = TextOverflow.Ellipsis)
                // Scrolling draws this line again only when the number moves.
                val percent by remember(page) {
                    // A lock may free the book in the middle of a scroll.
                    derivedStateOf {
                        runCatching { r.open.percent(page.chapter, page.at, page.paragraphs.size.toUInt(), !page.list.canScrollForward) }.getOrDefault(0u)
                    }
                }
                Text("${page.chapter + 1u}/${r.chapters.size} · $percent%", style = Tc.small)
            }
            Box {
                IconTap("menu", "Menu") { menu = true }
                DropdownMenu(menu, { menu = false }) {
                    val item = @Composable { label: String, tap: () -> Unit ->
                        DropdownMenuItem({ Text(label, style = Tc.mono) }, { menu = false; tap() })
                    }
                    item("Contents") { marks = Marks.Contents }
                    item("Bookmarks") { marks = Marks.Bookmarks }
                    if (marks == null) {
                        val at = page.at
                        val here = m.bookmarks(r).any { it.chapter == page.chapter && it.paragraph == at }
                        item(if (here) "Remove bookmark" else "Add bookmark") { m.bookDo { a.switchBookmark(r.open, page.chapter, at) } }
                    }
                    KeepOpen("Larger text") { m.bookDo { a.resizeBook(true) } }
                    KeepOpen("Smaller text") { m.bookDo { a.resizeBook(false) } }
                    KeepOpen("Colours: ${look.colours}") { m.bookDo { a.nextBookColours() } }
                }
            }
        }
        // The page does not jump by itself.
        if (r.away != null) Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("You read on another device", style = Tc.small, modifier = Modifier.weight(1f))
            Flat("Go there", enabled = !m.busy) { marks = null; m.goThere(r) }
        }
        Line()
        Box(Modifier.fillMaxSize().background(back)) {
            val style = TextStyle(fontFamily = FontFamily.SansSerif, fontSize = look.size.toInt().sp, lineHeight = (look.size.toInt() * 1.45f).sp, color = ink)
            when (marks) {
                null -> ChapterText(m, r, page, style, go)
                Marks.Contents -> MarkList(r.chapters.mapIndexed { n, t -> BookPlace(n.toUInt(), 0u, t.ifEmpty { "Chapter ${n + 1}" }) }, page.chapter.toInt(), ink, go, null)
                Marks.Bookmarks -> MarkList(
                    m.bookmarks(r).map { BookPlace(it.chapter, it.paragraph, "${it.chapter + 1u}: ${it.words}") }, 0, ink, go,
                ) { at -> m.bookDo { a.switchBookmark(r.open, at.chapter, at.paragraph) } }
            }
        }
    }
}

private class BookPlace(val chapter: UInt, val paragraph: UInt, val name: String)

/** The contents or the bookmarks, in place of the text. */
@Composable
private fun MarkList(marks: List<BookPlace>, first: Int, ink: Color, go: (UInt, UInt) -> Unit, remove: ((BookPlace) -> Unit)?) {
    if (marks.isEmpty()) Text("No bookmarks yet: Add bookmark, in the menu, keeps your place.", style = Tc.mono.copy(color = ink), modifier = Modifier.padding(16.dp))
    LazyColumn(Modifier.fillMaxSize(), state = remember { LazyListState(first) }) {
        itemsIndexed(marks) { _, mark ->
            Row(
                Modifier.fillMaxWidth().clickable { go(mark.chapter, mark.paragraph) }.padding(horizontal = 16.dp).heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(mark.name, style = Tc.mono.copy(color = ink), maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                if (remove != null) IconTap("close", "Remove bookmark", ink) { remove(mark) }
            }
        }
    }
}

@Composable
private fun ChapterText(m: Model, r: Reading, page: Page, style: TextStyle, go: (UInt, UInt) -> Unit) {
    // Of the pictures seen: one scrolled back to takes its room at once.
    val sizes = remember(page) { mutableStateMapOf<UInt, IntSize>() }
    LazyColumn(Modifier.fillMaxSize(), state = page.list, contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp)) {
        itemsIndexed(page.paragraphs) { _, p ->
            when (p) {
                is BookParagraph.Text -> Paragraph(p, style)
                is BookParagraph.Picture -> BookPicture(m, r.open, p.number, sizes, style)
            }
        }
        item {
            Row(Modifier.fillMaxWidth().padding(vertical = 24.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (page.chapter > 0u) Flat("Previous", enabled = !m.busy, color = Tc.dim) { go(page.chapter - 1u, 0u) }
                if (page.chapter.toInt() + 1 < r.chapters.size) Flat("Next chapter", enabled = !m.busy) { go(page.chapter + 1u, 0u) }
            }
        }
    }
}

@Composable
private fun Paragraph(p: BookParagraph.Text, style: TextStyle) {
    val text = remember(p) {
        buildAnnotatedString {
            for (s in p.spans) {
                val look = SpanStyle(
                    fontWeight = if (s.bold) FontWeight.Bold else null,
                    fontStyle = if (s.italic || p.quote) FontStyle.Italic else null,
                )
                withStyle(look) { append(s.text) }
            }
        }
    }
    val size = style.fontSize
    Text(
        text,
        style = if (p.heading) style.copy(fontWeight = FontWeight.Bold, fontSize = size * 1.3f, lineHeight = size * 1.8f) else style,
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = if (p.quote || p.verse) 24.dp else 0.dp, bottom = if (p.spaced) 12.dp else 0.dp)
            .semantics { if (p.heading) heading() },
    )
}

/** Our own copy of the picture, through the isolated decoder all the same. */
@Composable
private fun BookPicture(m: Model, book: OpenBook, number: UInt?, sizes: MutableMap<UInt, IntSize>, style: TextStyle) {
    val context = LocalContext.current
    var bitmap by remember(book, number) { mutableStateOf<Bitmap?>(null) }
    LaunchedEffect(book, number) {
        number ?: return@LaunchedEffect
        // One only flung past is not decoded.
        delay(100)
        val made = withContext(Dispatchers.Default) {
            runCatching { book.picture(number)?.let { toBitmap(DecoderSandbox.decode(context, it, m.imagePixels)) } }.getOrNull()
        } ?: return@LaunchedEffect
        sizes[number] = IntSize(made.width, made.height)
        bitmap = made
    }
    val shown = bitmap
    val size = sizes[number]
    // A small one is not blown up over the whole width.
    val room = { w: Int, h: Int -> Modifier.widthIn(max = w.dp).fillMaxWidth().aspectRatio(w.toFloat() / h) }
    Box(Modifier.fillMaxWidth().padding(bottom = 12.dp), contentAlignment = Alignment.Center) { when {
        shown != null -> Image(shown.asImageBitmap(), contentDescription = "picture", modifier = room(shown.width, shown.height))
        size != null -> Box(room(size.width, size.height))
        else -> Text("[picture]", style = style, modifier = Modifier.fillMaxWidth())
    } }
}
