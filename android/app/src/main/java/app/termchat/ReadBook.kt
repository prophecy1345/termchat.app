package app.termchat

import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.res.Resources
import android.graphics.Bitmap
import android.os.SystemClock
import android.provider.Settings
import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitLongPressOrCancellation
import androidx.compose.foundation.gestures.awaitVerticalTouchSlopOrCancellation
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.verticalDrag
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.keepScreenOn
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.intl.LocaleList
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.style.Hyphens
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.ResolvedTextDirection
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import app.termchat.engine.BookFace
import app.termchat.engine.BookLook
import app.termchat.engine.BookLookStep
import app.termchat.engine.BookParagraph
import app.termchat.engine.BookView
import app.termchat.engine.CharPlace
import app.termchat.engine.FoundView
import app.termchat.engine.HighlightView
import app.termchat.engine.OpenBook
import app.termchat.engine.PageBlock
import app.termchat.engine.PageStart
import app.termchat.engine.PlaceView
import app.termchat.engine.TextPlace
import app.termchat.engine.cutPages
import kotlin.coroutines.cancellation.CancellationException
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sqrt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext

/** A place in a chapter: characters `into` a paragraph, as the engine counts them, and how many to point out. */
data class Spot(val paragraph: Int, val into: Int = 0, val found: Int = 0) {
    companion object { val END = Spot(Int.MAX_VALUE) }
}

/** Text chosen on the page, the highlight [old] or new. */
class Selection(val from: Spot, val to: Spot, val old: HighlightView? = null)

private operator fun Spot.compareTo(o: Spot) = compareValuesBy(this, o, Spot::paragraph, Spot::into)

internal fun Spot.place() = TextPlace(paragraph.toUInt(), into.toUInt())

private fun TextPlace.spot() = Spot(paragraph.toInt(), into.toInt())

/** ADR-104: a chapter laid out for one size of the screen and of the text. */
class Laid(
    private val paragraphs: List<BookParagraph>,
    val blocks: List<Block>,
    private val starts: List<PageStart>,
    /** The same, by characters. */
    private val spots: List<Spot>,
    /** What page of the book each one shows, up to its end. */
    val numbers: List<UInt>,
) {
    /** One paragraph's [text], or a picture's [size]; [indent] is on its left. */
    class Block(val text: TextLayoutResult?, val size: Size, val indent: Float, val after: Float)

    /** The lines of [block] on a page, from [top] to [bottom] of its own. */
    class Piece(val block: Int, val top: Float, val bottom: Float, val y: Float)

    val pages get() = starts.size

    fun start(page: Int) = spots[page]

    fun with(spot: Spot): Int = spots.indices.last { n -> n == 0 || compareValuesBy(spots[n], spot, Spot::paragraph, Spot::into) <= 0 }

    /** The paragraphs that begin on [page]; none: the one that fills it. */
    fun own(page: Int): IntRange {
        val from = starts[page]
        val next = starts.getOrNull(page + 1)
        val first = from.block.toInt() + if (from.line > 0u) 1 else 0
        val last = if (next == null) blocks.lastIndex else next.block.toInt() - if (next.line > 0u) 0 else 1
        return if (first <= last) first..last else from.block.toInt()..from.block.toInt()
    }

    fun pieces(page: Int): List<Piece> {
        val from = starts[page]
        val next = starts.getOrNull(page + 1)
        val all = mutableListOf<Piece>()
        var y = 0f
        for (n in from.block.toInt()..(next?.block?.toInt() ?: blocks.lastIndex)) {
            val b = blocks[n]
            val top = if (n == from.block.toInt() && from.line > 0u) b.text!!.getLineTop(from.line.toInt()) else 0f
            val bottom = if (n == next?.block?.toInt()) { if (next.line == 0u) break else b.text!!.getLineTop(next.line.toInt()) } else b.size.height
            all += Piece(n, top, bottom, y)
            y += bottom - top + b.after
        }
        return all
    }

    /** What part of [text] in paragraph [block] is within [from]..[to]. */
    private fun part(block: Int, text: String, from: Spot, to: Spot): IntRange? {
        val edge = { s: Spot -> if (s.paragraph < block) 0 else if (s.paragraph > block) text.length else text.at(s.into) }
        return (edge(from) until edge(to)).takeIf { !it.isEmpty() }
    }

    fun path(p: Piece, from: Spot, to: Spot): Path? {
        val text = blocks[p.block].text ?: return null
        return part(p.block, text.layoutInput.text.text, from, to)?.let { text.stretch(it.first, it.last + 1) }
    }

    /** The word nearest to [at]. */
    fun word(pieces: List<Piece>, at: Offset): Pair<Spot, Spot>? {
        val away = { p: Piece -> maxOf(p.y - at.y, at.y - (p.y + p.bottom - p.top), 0f) }
        val p = pieces.filter { blocks[it.block].text != null }.minByOrNull(away) ?: return null
        val text = blocks[p.block].text!!
        val word = text.getWordBoundary(text.nearest(Offset(at.x - blocks[p.block].indent, (at.y - p.y + p.top).coerceIn(p.top, p.bottom - 1))))
        val all = text.layoutInput.text.text
        return Spot(p.block, all.codePointCount(0, word.start)) to Spot(p.block, all.codePointCount(0, word.end))
    }

    /** Below the first ([end]: the last) character of a selection, if it is on the page. */
    fun handle(pieces: List<Piece>, spot: Spot, end: Boolean): Offset? {
        for (p in pieces) {
            val text = blocks[p.block].text.takeIf { p.block == spot.paragraph } ?: continue
            val all = text.layoutInput.text.text
            val n = all.at(spot.into) - if (end) 1 else 0
            if (n !in all.indices) continue
            val box = text.box(n)
            if (box.center.y in p.top..p.bottom) return Offset((if (end) box.right else box.left) + blocks[p.block].indent, box.bottom + p.y - p.top)
        }
        return null
    }

    /** All the text of [page]. */
    fun all(page: Int): Selection {
        val last = blocks.lastIndex
        val end = spots.getOrNull(page + 1) ?: Spot(last, blocks[last].text?.layoutInput?.text?.text?.let { it.codePointCount(0, it.length) } ?: 0)
        return Selection(start(page).copy(found = 0), end)
    }

    /** What a screen reader says for [page]. */
    fun words(page: Int): String {
        val end = if (page + 1 < pages) start(page + 1) else null
        val from = start(page)
        return (from.paragraph..minOf(end?.paragraph ?: blocks.lastIndex, blocks.lastIndex)).joinToString("\n") { n ->
            val text = blocks[n].text?.layoutInput?.text?.text ?: return@joinToString "[picture]"
            text.substring(if (n == from.paragraph) text.at(from.into) else 0, if (n == end?.paragraph) text.at(end.into) else text.length)
        }
    }

    /** The footnotes marked on [page], and where in [pieces] the marks are. */
    fun notes(pieces: List<Piece>): List<Pair<UInt, Rect>> = pieces.flatMap { piece ->
        val text = blocks[piece.block].text ?: return@flatMap emptyList()
        var at = 0
        (paragraphs[piece.block] as BookParagraph.Text).spans.mapNotNull { s ->
            val from = at
            at += s.text.length
            val note = s.note ?: return@mapNotNull null
            val box = text.box(from).let { a -> val b = text.box(at - 1); if (b.top == a.top) a.copy(right = b.right) else a }
            if (box.center.y in piece.top..piece.bottom) note to box.translate(blocks[piece.block].indent, piece.y - piece.top) else null
        }
    }
}

/**
 * How much wider each space of a justified line is drawn than the layout says: it counts the space the
 * line ends with. 0 where it is right.
 * shortcut: a line from right to left keeps the layout's answer, until a book in such a language is reported.
 */
private fun TextLayoutResult.widened(line: Int): Float {
    val from = getLineStart(line)
    if (layoutInput.style.textAlign != TextAlign.Justify || line == lineCount - 1 || getParagraphDirection(from) == ResolvedTextDirection.Rtl) return 0f
    val end = getLineEnd(line, visibleEnd = true)
    val spaces = spaces(from, end)
    return if (spaces == 0) 0f else (size.width - getBoundingBox(end - 1).right) / spaces
}

private fun TextLayoutResult.spaces(from: Int, to: Int) = (from until to).count { layoutInput.text[it] == ' ' }

/** Where the character at [n] is drawn. */
private fun TextLayoutResult.box(n: Int): Rect {
    val line = getLineForOffset(n)
    return getBoundingBox(n).translate(widened(line) * spaces(getLineStart(line), n), 0f)
}

/** The characters from [from] up to [to], as drawn. */
private fun TextLayoutResult.stretch(from: Int, to: Int): Path {
    if (layoutInput.style.textAlign != TextAlign.Justify) return getPathForRange(from, to)
    val path = Path()
    for (line in getLineForOffset(from)..getLineForOffset(to - 1)) {
        if (widened(line) == 0f) {
            path.addPath(getPathForRange(maxOf(from, getLineStart(line)), minOf(to, getLineEnd(line))))
            continue
        }
        val end = getLineEnd(line, visibleEnd = true)
        val (first, last) = maxOf(from, getLineStart(line)) to minOf(to, end)
        if (first >= last) continue
        val right = if (last < end) box(last).left else box(last - 1).right
        path.addRect(Rect(box(first).left, getLineTop(line), right, getLineBottom(line)))
    }
    return path
}

/** The character drawn nearest to [at]. */
private fun TextLayoutResult.nearest(at: Offset): Int {
    val line = getLineForVerticalPosition(at.y)
    if (widened(line) == 0f) return getOffsetForPosition(at)
    return (getLineStart(line) until getLineEnd(line, visibleEnd = true)).minBy { abs(box(it).center.x - at.x) }
}

/** Where character [n] is. */
private fun String.at(n: Int) = offsetByCodePoints(0, n.coerceIn(0, codePointCount(0, length)))

/** A chapter on screen. */
class Page(val chapter: UInt, val paragraphs: List<BookParagraph>, spot: Spot) {
    /** The first words in view: they stay there when the layout changes. */
    private var first = spot
    var found by mutableStateOf(spot.takeIf { it.found > 0 })
        private set
    var laid by mutableStateOf<Laid?>(null)
        private set
    var now by mutableIntStateOf(0)
        private set

    /** What the engine keeps: the paragraph gone to, then the page's own first. */
    var place = spot.paragraph.coerceIn(0, maxOf(paragraphs.lastIndex, 0))
        private set

    /** For [Reading.back]: the first words, not only their paragraph. */
    val spot get() = first.copy(found = 0)
    val last get() = laid.let { it != null && now == it.pages - 1 }

    fun show(l: Laid) {
        laid = l
        now = l.with(first)
        if (place !in l.own(now)) place = l.own(now).first
    }

    /** `false`: there is no such page. */
    fun turn(by: Int): Boolean {
        val l = laid ?: return false
        if (now + by !in 0 until l.pages) return false
        now += by
        first = l.start(now)
        place = l.own(now).first
        found = null
        return true
    }

    /** Points [spot] out if it is in view. */
    fun point(spot: Spot): Boolean {
        if (laid?.with(spot) != now) return false
        found = spot
        return true
    }

    fun go(spot: Spot) {
        first = spot
        found = spot.takeIf { it.found > 0 }
        place = spot.paragraph.coerceIn(0, maxOf(paragraphs.lastIndex, 0))
        laid?.let(::show)
    }
}

/** ADR-102: the open book. [open] holds the file key: [Model.closeBook] frees it. */
class Reading(val book: BookView, val open: OpenBook, val chapters: List<String>, val pages: UInt, first: Page) {
    /** [kept]: what was kept then; [note]: a footnote's note is being read, the paragraph after it. */
    class Left(val chapter: UInt, val spot: Spot, val number: UInt?, val kept: Pair<UInt, UInt>, note: UInt?) {
        var note by mutableStateOf(note)
    }

    var page by mutableStateOf(first)

    /** Counts the chapters asked for: only the last one is shown. */
    var asked = 0

    /** ADR-103: where another device stopped, while this is open. */
    var away by mutableStateOf<PlaceView?>(null)

    /** ADR-104: where a jump left from; in memory only. */
    val back = mutableStateListOf<Left>()

    /** Just jumped: the way back is on the page itself. */
    var jumped by mutableStateOf(false)
        private set
    var bars by mutableStateOf(true)

    /** ADR-104: the text chosen; it goes with the page. */
    var selected by mutableStateOf<Selection?>(null)

    /** Its end is in the lower half of the page. */
    var low by mutableStateOf(false)

    /** A list is over the page. */
    var covered = false

    /** Counts the turns: the screen stays on for a while after each. */
    var turns by mutableIntStateOf(0)
        private set

    fun turned() { turns++; bars = false; jumped = false; selected = null }

    /** Where a footnote was pressed, while its note is being read. */
    val noted get() = back.lastOrNull()?.takeIf { it.note != null }

    /** The place to keep: a look at a note does not move it. */
    val kept get() = noted?.kept ?: (page.chapter to page.place.toUInt())

    /** How bright the screen is while the book is open; `null`: as the system has it. */
    var light by mutableStateOf<Float?>(null)

    fun leave(note: UInt? = null) {
        turned()
        if (back.size >= 20) back.removeAt(0)
        back += Left(page.chapter, page.spot, page.laid?.numbers?.getOrNull(page.now), kept, note)
        jumped = true
    }

    /** A page was turned within the chapter. */
    fun leafed() {
        val left = noted ?: return
        val laid = page.laid ?: return
        // Back at the footnote, the way back is over; past the note, one reads on.
        // By the place kept: a footnote in the notes is in their chapter, the reader is not.
        if (left.chapter == page.chapter && laid.with(left.spot) == page.now) back.removeAt(back.lastIndex)
        else if (left.kept.first == page.chapter && laid.start(page.now).paragraph >= left.note!!.toInt()) left.note = null
    }
}

private enum class Over { Contents, Bookmarks, Highlights, Search }

private const val SCREEN_ON = 10 * 60_000L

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
    var awake by remember(r) { mutableStateOf(true) }
    LaunchedEffect(r, r.turns) {
        awake = true
        delay(SCREEN_ON)
        awake = false
    }
    val dark = Tc.bg.luminance() < 0.5f
    val look = remember(m.version, dark) { a.bookLook(dark) }
    val highlights = remember(m.version, r) { a.highlights(r.open) }
    val colours = look.highlights.map { Color(0xFF000000 or it.back.toLong()) }
    var over by remember(r) { mutableStateOf<Over?>(null) }
    SideEffect { r.covered = over != null }
    var asked by remember(r) { mutableStateOf(false) }
    val query = remember(r) { mutableStateOf("") }
    val found = remember(r) { mutableStateOf<List<FoundView>?>(null) }
    BackHandler(enabled = over != null || r.selected != null || r.noted != null) {
        if (over != null) over = null else if (r.selected != null) r.selected = null else if (!m.busy) m.jumpBack(r)
    }
    val window = LocalActivity.current?.window
    val lit = { light: Float -> window?.run { attributes = attributes.apply { screenBrightness = light } } }
    LaunchedEffect(window, r.light) { r.light?.let(lit) }
    DisposableEffect(window) { onDispose { lit(WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE) } }
    val rgb = { c: UInt?, else_: Color -> c?.let { Color(0xFF000000 or it.toLong()) } ?: else_ }
    val back = rgb(look.back, Tc.bg)
    val ink = rgb(look.text, Tc.text)
    val accent = rgb(look.accent, Tc.lime)
    val go = { chapter: UInt, spot: Spot -> over = null; m.jump(r, chapter, spot) }
    val page = r.page
    val marks = remember(m.version, page, page.now, page.laid) {
        val own = page.laid?.own(page.now) ?: IntRange.EMPTY
        m.bookmarks(r).filter { it.chapter == page.chapter && it.paragraph.toInt() in own }
    }
    val bookmark = {
        m.bookDo {
            if (marks.isEmpty()) a.switchBookmark(r.open, page.chapter, page.place.toUInt())
            for (b in marks) a.switchBookmark(r.open, b.chapter, b.paragraph)
        }
    }
    val bar = @Composable { corner: @Composable () -> Unit ->
        Column(Modifier.background(Tc.bg).pointerInput(Unit) { detectTapGestures {} }) {
            Row(Modifier.fillMaxWidth().padding(start = 12.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                IconTap("back", "Close book") { if (over != null) over = null else m.screen = Screen.Books }
                Column(Modifier.weight(1f).padding(horizontal = 8.dp)) {
                    Text(r.book.title, style = Tc.mono, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    page.laid?.let { Text(left(it.pages - 1 - page.now), style = Tc.small) }
                }
                BookMenu(m, r, look, { over = it }) { asked = true }
                corner()
            }
            Line()
        }
    }
    Box(Modifier.fillMaxSize().background(back).then(if (awake) Modifier.keepScreenOn() else Modifier)) {
        val lang = remember(r) { r.open.lang() }
        val style = look.text(ink, lang)
        when (over) {
            null -> {
                Column {
                    BookPage(m, r, page, style, SIDES[look.margins.toInt()], accent, highlights.filter { it.chapter == page.chapter }, colours, Modifier.weight(1f)) { n ->
                        runCatching { r.open.note(n) }.onSuccess { m.jumpToNote(r, it) }.onFailure { m.notice = it.message ?: "$it" }
                    }
                    Foot(m, r, page, style, accent)
                }
                val corner = @Composable {
                    val label = if (marks.isEmpty()) "Add bookmark" else "Remove bookmark"
                    Box(
                        // Without the bar it hangs above the first line.
                        Modifier.size(CORNER).semantics { contentDescription = label }.clickable(onClick = bookmark).padding(top = if (r.bars) 0.dp else 4.dp),
                        contentAlignment = if (r.bars) Alignment.Center else Alignment.TopCenter,
                    ) {
                        if (r.bars || marks.isNotEmpty()) PixelIcon(if (marks.isEmpty()) "bookmark_open" else "bookmark", if (r.bars) Tc.lime else accent, 18.dp)
                    }
                }
                val chosen = r.selected
                when {
                    // Away from the end of the text it is about.
                    chosen != null -> SelectionBar(m, r, chosen, look, colours, Modifier.align(if (r.low) Alignment.TopCenter else Alignment.BottomCenter))
                    r.bars -> bar(corner)
                    else -> Box(Modifier.align(Alignment.TopEnd)) { corner() }
                }
            }
            Over.Contents -> Column {
                bar {}
                MarkList(r.chapters.mapIndexed { n, t -> BookPlace(n.toUInt(), 0u, t.ifEmpty { "Chapter ${n + 1}" }) }, page.chapter.toInt(), ink, go, null)
            }
            Over.Bookmarks -> Column {
                bar {}
                MarkList(m.bookmarks(r).map { BookPlace(it.chapter, it.paragraph, "${it.chapter + 1u}: ${it.words}") }, 0, ink, go) { at ->
                    m.bookDo { a.switchBookmark(r.open, at.chapter, at.paragraph) }
                }
            }
            Over.Highlights -> Column {
                bar {}
                HighlightList(m, r, highlights, colours, ink, go)
            }
            Over.Search -> Column {
                bar {}
                Search(m, r, query, found, ink, accent, go)
            }
        }
    }
    if (asked) GoToPage(r, { asked = false }) { asked = false; m.jumpToPage(r, it) }
}

private val CORNER = 56.dp

private fun left(pages: Int) = when (pages) {
    0 -> "last page of the chapter"
    1 -> "1 page left in chapter"
    else -> "$pages pages left in chapter"
}

@Composable
private fun BookMenu(m: Model, r: Reading, look: BookLook, open: (Over) -> Unit, ask: () -> Unit) {
    val a = m.account ?: return
    var menu by remember { mutableStateOf(false) }
    Box {
        IconTap("menu", "Menu") { menu = true }
        DropdownMenu(menu, { menu = false }) {
            val item = @Composable { label: String, tap: () -> Unit ->
                DropdownMenuItem({ Text(label, style = Tc.mono) }, { menu = false; tap() })
            }
            r.back.lastOrNull()?.let { item(backTo(it)) { m.jumpBack(r) } }
            item("Contents") { open(Over.Contents) }
            item("Bookmarks") { open(Over.Bookmarks) }
            item("Highlights") { open(Over.Highlights) }
            item("Search") { open(Over.Search) }
            item("Go to page", ask)
            KeepOpen("Larger text") { m.bookDo { a.resizeBook(true) } }
            KeepOpen("Smaller text") { m.bookDo { a.resizeBook(false) } }
            KeepOpen("Colours: ${look.colours}") { m.bookDo { a.nextBookColours() } }
            val step = { what: BookLookStep -> m.bookDo { a.changeBookLook(what) } }
            KeepOpen("Font: ${look.font.name.lowercase()}") { step(BookLookStep.FONT) }
            KeepOpen("Line spacing: ${look.spacing}") { step(BookLookStep.SPACING) }
            KeepOpen("Margins: ${look.marginsName}") { step(BookLookStep.MARGINS) }
            KeepOpen("Justified: ${if (look.justified) "on" else "off"}") { step(BookLookStep.JUSTIFIED) }
            KeepOpen("Volume keys turn pages: ${if (m.volumeTurns) "on" else "off"}") { m.volumeTurns(!m.volumeTurns) }
        }
    }
}

/** ADR-104: how the text of a page looks; hyphens as [lang], the language of the book, has them. */
private fun BookLook.text(ink: Color, lang: String) = TextStyle(
    fontFamily = when (font) {
        BookFace.SANS -> FontFamily.SansSerif
        BookFace.SERIF -> FontFamily.Serif
        BookFace.MONO -> FontFamily.Monospace
    },
    fontSize = size.toInt().sp,
    lineHeight = (size.toInt() * line).sp,
    color = ink,
    textAlign = if (justified) TextAlign.Justify else TextAlign.Start,
    hyphens = if (lang.isEmpty()) Hyphens.None else Hyphens.Auto,
    localeList = lang.ifEmpty { null }?.let(::LocaleList),
    // The quick way hyphenates only a word wider than the line.
    lineBreak = if (lang.isEmpty()) LineBreak.Simple else LineBreak.Paragraph,
)

private fun backTo(left: Reading.Left) = if (left.number == null) "Back" else "Back to p. ${left.number}"

/** Where one is; or what another device or a jump offers. */
@Composable
private fun Foot(m: Model, r: Reading, page: Page, style: TextStyle, accent: Color) {
    val small = Tc.small.copy(color = style.color)
    val tap = @Composable { label: String, go: () -> Unit ->
        Text(label, style = small.copy(color = accent), modifier = Modifier.clickable(enabled = !m.busy, onClick = go).padding(vertical = 10.dp))
    }
    Row(Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(horizontal = 20.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        val before = r.back.lastOrNull()
        val laid = page.laid
        when {
            // The page does not jump by itself.
            r.away != null -> {
                Text("You read on another device", style = small, modifier = Modifier.weight(1f))
                tap("Go there") { m.goThere(r) }
            }
            before != null && (r.jumped || r.noted != null) -> tap(backTo(before)) { m.jumpBack(r) }
        }
        if (r.away == null && laid != null) {
            // A lock may free the book meanwhile.
            val percent = runCatching { r.open.percent(page.chapter, page.place.toUInt(), page.paragraphs.size.toUInt(), page.last) }.getOrDefault(0u)
            Text(
                "${page.now + 1} of ${laid.pages} · p. ${laid.numbers[page.now]} of ${r.pages} · $percent%",
                style = small, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                textAlign = TextAlign.End,
            )
        }
    }
}


@Composable
private fun BookPage(m: Model, r: Reading, page: Page, style: TextStyle, side: Dp, accent: Color, highlights: List<HighlightView>, colours: List<Color>, modifier: Modifier, note: (UInt) -> Unit) {
    val density = LocalDensity.current
    // Without its cache one may be used off the main thread.
    val measurer = rememberTextMeasurer(cacheSize = 0)
    var size by remember { mutableStateOf(IntSize.Zero) }
    LaunchedEffect(page, size, style, accent, density) {
        if (size.width <= 0 || size.height <= 0) return@LaunchedEffect
        val laid = withContext(Dispatchers.Default) {
            runCatching { layOut(page, r.open, measurer, density, size, style, accent) { ensureActive() } }
        }
        laid.onSuccess(page::show).onFailure { if (it !is CancellationException && m.reading === r) m.notice = it.message ?: "$it" }
    }
    val laid = page.laid
    val pieces = remember(laid, page.now) { laid?.pieces(page.now).orEmpty() }
    val notes = remember(pieces) { laid?.notes(pieces).orEmpty() }
    val at = { spot: Spot -> highlights.lastOrNull { it.from.spot() <= spot && spot < it.to.spot() } }
    val choose = { h: HighlightView -> r.bars = false; r.selected = Selection(h.from.spot(), h.to.spot(), h) }
    // Exactly a highlight there is: its note stays.
    val pick = { from: Spot, to: Spot, old: HighlightView? -> Selection(from, to, highlights.find { it.from.spot() == from && it.to.spot() == to } ?: old) }
    // The page may turn under the finger that selects, or between two taps.
    val now by rememberUpdatedState(Shown(page, laid, pieces, at, pick))
    val selected = r.selected
    val first = selected?.let { laid?.handle(pieces, it.from, false) }
    val last = selected?.let { laid?.handle(pieces, it.to, true) }
    SideEffect { (last ?: first)?.let { r.low = it.y > size.height / 2 } }
    Box(
        modifier.fillMaxWidth()
            .pointerInput(page, notes, highlights, side) {
                detectTapGestures { at ->
                    val inside = at - Offset(side.toPx(), TOP.toPx())
                    val near = notes.map { (n, box) -> n to box.inflate(12.dp.toPx()) }.filter { inside in it.second }
                        .minByOrNull { (it.second.center - inside).getDistanceSquared() }
                    when {
                        r.selected != null -> r.selected = null
                        near != null -> note(near.first)
                        at.x < size.width * 0.3f -> m.turn(r, -1)
                        at.x > size.width * 0.7f -> m.turn(r, 1)
                        else -> now.let { on -> on.laid?.word(on.pieces, inside)?.let { on.at(it.first) } }?.let(choose) ?: run { r.bars = !r.bars }
                    }
                }
            }
            .pointerInput(page) {
                var moved = 0f
                detectHorizontalDragGestures(
                    onDragStart = { moved = 0f },
                    onDragEnd = { if (moved < -40.dp.toPx()) m.turn(r, 1) else if (moved > 40.dp.toPx()) m.turn(r, -1) },
                ) { _, by -> moved += by }
            }
            .brightening(r)
            .selecting(r, side) { now }
            .semantics {
                if (laid != null) text = AnnotatedString(laid.words(page.now))
                customActions = listOf(
                    CustomAccessibilityAction("Next page") { m.turn(r, 1); true },
                    CustomAccessibilityAction("Previous page") { m.turn(r, -1); true },
                    CustomAccessibilityAction(if (r.bars) "Hide the bar" else "Show the bar") { r.bars = !r.bars; true },
                    CustomAccessibilityAction("Select this page") { r.bars = false; r.selected = laid?.all(page.now)?.let { pick(it.from, it.to, null) }; true },
                ) + notes.mapIndexed { n, (number, _) -> CustomAccessibilityAction("Footnote ${n + 1}") { note(number); true } }
            }
            .padding(start = side, end = side, top = TOP)
            .onSizeChanged { size = it },
    ) {
        if (laid == null) return@Box
        Canvas(Modifier.fillMaxSize()) {
            for (p in pieces) {
                val b = laid.blocks[p.block]
                val text = b.text ?: continue
                translate(b.indent, p.y - p.top) {
                    // Italics may lean out of the sides.
                    clipRect(-b.indent - side.toPx(), p.top, size.width + side.toPx(), p.bottom) {
                        for (h in highlights) {
                            val path = laid.path(p, h.from.spot(), h.to.spot()) ?: continue
                            drawPath(path, colours[h.colour.toInt() % colours.size])
                        }
                        selected?.let { s -> laid.path(p, s.from, s.to)?.let { drawPath(it, accent.copy(alpha = 0.3f)) } }
                        page.found?.takeIf { it.paragraph == p.block }?.let { f ->
                            val all = text.layoutInput.text.text
                            drawPath(text.stretch(all.at(f.into), all.at(f.into + f.found)), accent.copy(alpha = 0.3f))
                        }
                        drawText(text)
                    }
                }
            }
            // A note is told by a small square at the end of its text.
            for (h in highlights) if (h.note.isNotEmpty()) laid.handle(pieces, h.to.spot(), true)?.let {
                drawRect(accent, it - Offset(0f, 5.dp.toPx()), Size(5.dp.toPx(), 5.dp.toPx()))
            }
            for (handle in listOfNotNull(first, last)) drawCircle(accent, 7.dp.toPx(), handle + Offset(0f, 7.dp.toPx()))
        }
        for (p in pieces) {
            val b = laid.blocks[p.block]
            val picture = page.paragraphs[p.block] as? BookParagraph.Picture ?: continue
            key(p.block) {
                val room = with(density) { Modifier.offset(b.indent.toDp(), p.y.toDp()).size(b.size.width.toDp(), b.size.height.toDp()) }
                BookPicture(m, r.open, picture.number, style, room)
            }
        }
    }
}

private val TOP = 28.dp

/** The margins, by [BookLook.margins]. */
private val SIDES = listOf(8.dp, 20.dp, 40.dp)

/** What is on screen while a finger selects. */
private class Shown(
    val page: Page, val laid: Laid?, val pieces: List<Laid.Piece>, val at: (Spot) -> HighlightView?,
    val pick: (Spot, Spot, HighlightView?) -> Selection,
)

/** The system's brightness, 0 to 1. Its scale ends at 255, but at 4095 on some phones (MIUI). */
@SuppressLint("DiscouragedApi")
private fun systemLight(context: Context): Float {
    val system = Resources.getSystem()
    val id = system.getIdentifier("config_screenBrightnessSettingMaximum", "integer", "android")
    val most = if (id == 0) 255 else system.getInteger(id)
    return (Settings.System.getInt(context.contentResolver, Settings.System.SCREEN_BRIGHTNESS, most / 2) / most.toFloat()).coerceIn(0f, 1f)
}

/** A finger up or down along the right edge makes the screen brighter or darker. */
@Composable
private fun Modifier.brightening(r: Reading): Modifier {
    val context = LocalContext.current
    return pointerInput(r) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false)
            // The handle of a selection may be there.
            if (down.isConsumed || down.position.x < size.width - 40.dp.toPx()) return@awaitEachGesture
            // The eye tells dark steps better: the finger moves the square root.
            var at = sqrt(r.light ?: systemLight(context))
            val by = { change: PointerInputChange, y: Float ->
                change.consume()
                at = (at - y / size.height).coerceIn(0.1f, 1f)
                r.light = at * at
            }
            val start = awaitVerticalTouchSlopOrCancellation(down.id, by) ?: return@awaitEachGesture
            verticalDrag(start.id) { by(it, it.positionChange().y) }
        }
    }
}

/** A long press takes a word, or the highlight there; dragged on, or by its ends, the text up to the finger. */
private fun Modifier.selecting(r: Reading, side: Dp, now: () -> Shown) = pointerInput(r, side) {
    val inside = { at: Offset -> at - Offset(side.toPx(), TOP.toPx()) }
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false)
        val near = { spot: Spot, end: Boolean ->
            now().let { it.laid?.handle(it.pieces, spot, end) }?.let { (it + Offset(0f, 7.dp.toPx()) - inside(down.position)).getDistance() } ?: Float.MAX_VALUE
        }
        val held = r.selected
        val (start, end) = held?.let { near(it.from, false) to near(it.to, true) } ?: (Float.MAX_VALUE to Float.MAX_VALUE)
        // Another text selected is another highlight: the one before it stays.
        var old: HighlightView? = null
        // The end that stays.
        val anchor = if (held != null && minOf(start, end) < 28.dp.toPx()) {
            old = held.old
            down.consume()
            if (start < end) held.to to held.to else held.from to held.from
        } else {
            val press = awaitLongPressOrCancellation(down.id) ?: return@awaitEachGesture
            val word = now().let { it.laid?.word(it.pieces, inside(press.position)) }?.takeIf { it.first < it.second } ?: return@awaitEachGesture
            r.bars = false
            val there = now().at(word.first)
            r.selected = if (there != null) Selection(there.from.spot(), there.to.spot(), there) else Selection(word.first, word.second)
            if (there != null) {
                // Its ends are moved by their handles.
                do { val event = awaitPointerEvent(); event.changes.forEach { it.consume() } } while (event.changes.any { it.pressed })
                return@awaitEachGesture
            }
            word
        }
        var at = down.position
        var edge = 0L
        while (true) {
            val event = withTimeoutOrNull(100) { awaitPointerEvent() }
            if (event != null) {
                val change = event.changes.firstOrNull { it.id == down.id } ?: break
                change.consume()
                if (!change.pressed) break
                at = change.position
            }
            // Held at the edge, the page turns and the selection goes on.
            val by = if (at.y > size.height - 32.dp.toPx()) 1 else if (at.y < 24.dp.toPx()) -1 else 0
            val time = SystemClock.elapsedRealtime()
            if (by == 0) edge = 0 else if (edge == 0L) edge = time else if (time - edge > 700) { if (now().page.turn(by)) r.leafed(); edge = time }
            if (event == null) continue
            val word = now().let { it.laid?.word(it.pieces, inside(at)) } ?: continue
            val from = if (word.first < anchor.first) word.first else anchor.first
            val to = if (word.second > anchor.second) word.second else anchor.second
            if (from < to) r.selected = now().pick(from, to, old)
        }
    }
}

/** What to do with the selected text. */
@Composable
private fun SelectionBar(m: Model, r: Reading, s: Selection, look: BookLook, colours: List<Color>, modifier: Modifier) {
    val context = LocalContext.current
    var writing by remember(s) { mutableStateOf(false) }
    val note = s.old?.note.orEmpty()
    Column(modifier.fillMaxWidth().background(Tc.surface).pointerInput(Unit) { detectTapGestures {} }.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (note.isNotEmpty()) Text(note, style = Tc.mono, modifier = Modifier.heightIn(max = 160.dp).verticalScroll(rememberScrollState()))
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            look.highlights.forEachIndexed { n, colour ->
                val chosen = s.old?.colour?.toInt() == n
                Box(
                    Modifier.size(44.dp).clickable(onClickLabel = "Highlight") { m.highlight(r, s, n.toUByte(), note) }
                        .semantics { contentDescription = colour.name; this.selected = chosen }
                        .padding(6.dp).background(colours[n], corner)
                        .border(if (chosen) 3.dp else 1.dp, if (chosen) Tc.text else Tc.line, corner),
                )
            }
            Spacer(Modifier.weight(1f))
            IconTap("close", "Close") { r.selected = null }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Flat("Copy") {
                m.bookDo {
                    // A book is no secret: the ordinary clipboard, and it is not cleared.
                    val text = r.open.text(r.page.chapter, s.from.place(), s.to.place())
                    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("termchat.app", text))
                    r.selected = null
                }
            }
            Flat(if (note.isEmpty()) "Note" else "Edit note") { writing = true }
            Flat("Quote") { m.quote(r, s) }
            s.old?.let { old -> Flat("Remove", color = Tc.danger) { m.bookDo { it.removeHighlight(r.open, old); r.selected = null } } }
        }
    }
    if (writing) {
        var text by remember { mutableStateOf(note) }
        AlertDialog(
            onDismissRequest = { writing = false },
            containerColor = Tc.surface,
            shape = corner,
            title = { Text("Note", style = Tc.name) },
            text = { Field(text, { t -> if (t.codePointCount(0, t.length) <= 2000) text = t }, "up to 2,000 characters", Modifier.fillMaxWidth(), singleLine = false) },
            confirmButton = { Flat("Save") { writing = false; m.highlight(r, s, s.old?.colour ?: 0u, text.trim()) } },
            dismissButton = { Flat("Cancel", color = Tc.dim) { writing = false } },
        )
    }
}

@Composable
private fun HighlightList(m: Model, r: Reading, all: List<HighlightView>, colours: List<Color>, ink: Color, go: (UInt, Spot) -> Unit) {
    if (all.isEmpty()) Text("No highlights yet: a long press on the text selects it.", style = Tc.mono.copy(color = ink), modifier = Modifier.padding(16.dp))
    // Their chapters are read for the first words.
    val words by produceState(emptyList<String>(), all) {
        value = withContext(Dispatchers.IO) { runCatching { r.open.excerpts(all) }.getOrDefault(emptyList()) }
    }
    LazyColumn(Modifier.fillMaxSize()) {
        itemsIndexed(all) { n, h ->
            Row(
                Modifier.fillMaxWidth().clickable { go(h.chapter, h.from.spot()) }.padding(horizontal = 16.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(16.dp).background(colours[h.colour.toInt() % colours.size], corner).border(1.dp, ink, corner))
                Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                    Text("${h.chapter + 1u}: ${words.getOrElse(n) { "" }}", style = Tc.mono.copy(color = ink), maxLines = 2, overflow = TextOverflow.Ellipsis)
                    if (h.note.isNotEmpty()) Text(h.note, style = Tc.small.copy(color = ink), maxLines = 3, overflow = TextOverflow.Ellipsis)
                }
                IconTap("close", "Remove highlight", ink) { m.bookDo { it.removeHighlight(r.open, h) } }
            }
        }
    }
}

/** ADR-104: a quote from a message, looked for in the books on this phone. */
@Composable
internal fun QuoteSearch(m: Model) {
    val a = m.account ?: return
    val stop = { m.quoting = false; a.stopQuote() }
    LaunchedEffect(Unit) {
        while (true) {
            delay(150)
            val answer = runCatching { a.quoteAnswer() }.onFailure { m.notice = it.message ?: "$it"; stop() }.getOrNull() ?: continue
            stop()
            val book = answer.book
            val at = answer.place
            if (book == null) m.notice = "These words are in none of the books on this device."
            else m.openBook(book, at.chapter, Spot(at.paragraph.toInt(), at.into.toInt(), answer.len.toInt()))
            return@LaunchedEffect
        }
    }
    AlertDialog(
        onDismissRequest = stop,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Looking in your books…", style = Tc.name) },
        text = { Text("Only on this device. The sender is not told.", style = Tc.mono) },
        confirmButton = { Flat("Stop", color = Tc.dim, onClick = stop) },
    )
}

/** Off the main thread; [go] throws when the answer is not needed any more. */
private fun layOut(page: Page, open: OpenBook, measurer: TextMeasurer, density: Density, room: IntSize, style: TextStyle, accent: Color, go: () -> Unit): Laid = with(density) {
    val wide = room.width.toFloat()
    val line = style.lineHeight.toPx()
    val blocks = page.paragraphs.map { p ->
        go()
        when (p) {
            is BookParagraph.Text -> {
                val indent = if (p.quote || p.verse) 24.dp.toPx() else 0f
                val own = if (p.heading) headed(style) else if (p.verse) style.copy(textAlign = TextAlign.Start) else style
                val text = measurer.measure(words(p, accent), own, constraints = Constraints(maxWidth = (wide - indent).roundToInt().coerceAtLeast(1)))
                Laid.Block(text, Size(wide - indent, text.getLineBottom(text.lineCount - 1)), indent, if (p.spaced) 12.dp.toPx() else 0f)
            }
            is BookParagraph.Picture -> {
                val sides = p.number?.let(open::pictureSides)
                // A small one is not blown up; one taller than the page is made to fit.
                val (w, h) = sides?.let { it.width.toInt().dp.toPx() to it.height.toInt().dp.toPx() } ?: (wide to line)
                val by = minOf(1f, wide / w, room.height / h)
                Laid.Block(null, Size(w * by, h * by), (wide - w * by) / 2, 12.dp.toPx())
            }
        }
    }
    val starts = cutPages(
        blocks.mapIndexed { n, b ->
            val lines = b.text?.let { t -> List(t.lineCount) { t.getLineBottom(it) - t.getLineTop(it) } } ?: listOf(b.size.height)
            PageBlock(lines, b.after, (page.paragraphs[n] as? BookParagraph.Text)?.heading == true)
        },
        room.height.toFloat(),
    )
    go()
    val places = starts.map { s ->
        val text = blocks.getOrNull(s.block.toInt())?.text
        Spot(s.block.toInt(), text?.let { it.layoutInput.text.text.codePointCount(0, it.getLineStart(s.line.toInt())) } ?: 0)
    }
    // A page ends where the next one begins.
    val ends = places.drop(1) + Spot(blocks.size)
    val numbers = open.pageNumbers(page.chapter, ends.map { CharPlace(page.chapter, it.paragraph.toUInt(), it.into.toUInt()) })
    Laid(page.paragraphs, blocks, starts, places, numbers)
}

private fun headed(style: TextStyle) = style.copy(fontWeight = FontWeight.Bold, fontSize = style.fontSize * 1.3f, lineHeight = style.lineHeight * 1.24f, textAlign = TextAlign.Start, hyphens = Hyphens.None)

private fun words(p: BookParagraph.Text, accent: Color) = buildAnnotatedString {
    for (s in p.spans) {
        val mark = s.note != null
        val look = SpanStyle(
            fontWeight = if (s.bold || mark) FontWeight.Bold else null,
            fontStyle = if (s.italic || p.quote) FontStyle.Italic else null,
            color = if (mark) accent else Color.Unspecified,
            baselineShift = if (mark) BaselineShift(0.3f) else null,
            fontSize = if (mark) 0.75.em else TextUnit.Unspecified,
        )
        withStyle(look) { append(s.text) }
    }
}

@Composable
private fun GoToPage(r: Reading, close: () -> Unit, go: (UInt) -> Unit) {
    val last = r.pages.toInt()
    var typed by remember { mutableStateOf("${r.page.laid?.numbers?.getOrNull(r.page.now) ?: 1u}") }
    val wanted = typed.toIntOrNull()?.takeIf { it in 1..last }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Go to page", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Field(typed, { t -> typed = t.filter { it in '0'..'9' }.take(6) }, "1 to $last")
                if (last > 1) Slider((wanted ?: 1).toFloat(), { typed = "${it.roundToInt()}" }, valueRange = 1f..last.toFloat(), colors = SliderDefaults.colors(inactiveTrackColor = Tc.line))
                Text("The book has $last pages, the same on all your devices.", style = Tc.small)
            }
        },
        confirmButton = { Flat("Go", enabled = wanted != null) { wanted?.let { go(it.toUInt()) } } },
        dismissButton = { Flat("Cancel", color = Tc.dim, onClick = close) },
    )
}

/** ADR-104: the words are in no settings and no log; they go with the book. */
@Composable
private fun Search(m: Model, r: Reading, query: MutableState<String>, found: MutableState<List<FoundView>?>, ink: Color, accent: Color, go: (UInt, Spot) -> Unit) {
    val a = m.account ?: return
    var words by query
    var running by remember { mutableStateOf(false) }
    // The list stays for the next look at it; new words look again.
    var asked by remember { mutableStateOf(words) }
    LaunchedEffect(words) {
        if (words == asked && found.value != null) return@LaunchedEffect
        found.value = null
        running = false
        runCatching { r.open.stopSearch() }
        if (words.isBlank()) return@LaunchedEffect
        delay(400)
        running = true
        val all = withContext(Dispatchers.IO) { runCatching { a.searchBook(r.open, words) } }
        running = false
        asked = words
        all.onSuccess { found.value = it }.onFailure { m.notice = it.message ?: "$it" }
    }
    DisposableEffect(r) { onDispose { runCatching { r.open.stopSearch() } } }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (words.isEmpty()) focus.requestFocus() }
    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Field(words, { words = it.take(200) }, "words in this book", Modifier.fillMaxWidth().focusRequester(focus))
        val all = found.value
        val say = when {
            running -> "looking…"
            all == null -> ""
            all.isEmpty() -> "Nothing found."
            all.size >= 500 -> "The first 500 places"
            else -> "Found: ${all.size}"
        }
        Text(say, style = Tc.small.copy(color = ink))
    }
    LazyColumn(Modifier.fillMaxSize()) {
        itemsIndexed(found.value.orEmpty()) { _, f ->
            val shown = remember(f) {
                val from = f.around.offsetByCodePoints(0, f.begins.toInt())
                val to = f.around.offsetByCodePoints(from, f.len.toInt())
                buildAnnotatedString {
                    append(f.around.substring(0, from))
                    withStyle(SpanStyle(color = accent, fontWeight = FontWeight.Bold)) { append(f.around.substring(from, to)) }
                    append(f.around.substring(to))
                }
            }
            Column(
                Modifier.fillMaxWidth().clickable(enabled = !m.busy) {
                    go(f.chapter, Spot(f.paragraph.toInt(), f.at.toInt(), f.len.toInt()))
                }.padding(horizontal = 16.dp, vertical = 10.dp),
            ) {
                Text(shown, style = Tc.mono.copy(color = ink), maxLines = 3, overflow = TextOverflow.Ellipsis)
                val name = r.chapters.getOrNull(f.chapter.toInt()).orEmpty().ifEmpty { "Chapter ${f.chapter + 1u}" }
                Text(name, style = Tc.small.copy(color = ink), maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

private class BookPlace(val chapter: UInt, val paragraph: UInt, val name: String)

/** The contents or the bookmarks, in place of the text. */
@Composable
private fun MarkList(marks: List<BookPlace>, first: Int, ink: Color, go: (UInt, Spot) -> Unit, remove: ((BookPlace) -> Unit)?) {
    if (marks.isEmpty()) Text("No bookmarks yet: a press in the top right corner of a page sets one.", style = Tc.mono.copy(color = ink), modifier = Modifier.padding(16.dp))
    LazyColumn(Modifier.fillMaxSize(), state = remember { LazyListState(first) }) {
        itemsIndexed(marks) { _, mark ->
            Row(
                Modifier.fillMaxWidth().clickable { go(mark.chapter, Spot(mark.paragraph.toInt())) }.padding(horizontal = 16.dp).heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(mark.name, style = Tc.mono.copy(color = ink), maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                if (remove != null) IconTap("close", "Remove bookmark", ink) { remove(mark) }
            }
        }
    }
}

/** Our own copy of the picture, through the isolated decoder all the same. */
@Composable
private fun BookPicture(m: Model, book: OpenBook, number: UInt?, style: TextStyle, room: Modifier) {
    val context = LocalContext.current
    var bitmap by remember(book, number) { mutableStateOf<Bitmap?>(null) }
    LaunchedEffect(book, number) {
        number ?: return@LaunchedEffect
        // One only leafed past is not decoded.
        delay(100)
        bitmap = withContext(Dispatchers.Default) {
            runCatching { book.picture(number)?.let { toBitmap(DecoderSandbox.decode(context, it, m.imagePixels)) } }.getOrNull()
        }
    }
    val shown = bitmap
    if (shown != null) Image(shown.asImageBitmap(), contentDescription = "picture", modifier = room)
    else Box(room, contentAlignment = Alignment.Center) { Text("[picture]", style = style, maxLines = 1) }
}
