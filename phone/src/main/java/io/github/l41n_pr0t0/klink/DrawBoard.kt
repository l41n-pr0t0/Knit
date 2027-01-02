package io.github.l41n_pr0t0.klink

import android.app.Activity
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Typeface
import android.graphics.pdf.PdfRenderer
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.toMutableStateList
import androidx.compose.runtime.withFrameMillis
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.PointerType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowCompat.getInsetsController
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.io.File
import androidx.compose.ui.graphics.luminance
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONTokener

/** Where a board was moved to, in the pad's units: times [s], then plus [x], [y]. */
internal data class Cam(val s: Float = 1f, val x: Float = 0f, val y: Float = 0f)

/** The page as the computer last drew it: how many strokes it holds, and where the board was then. */
internal class View(val path: String, val made: Long, val strokes: Int, val cam: Cam)

/** A drawing kept on the computer. */
internal class Kept(val id: String, val name: String, val changed: Long, val pages: Int, val thumb: ByteArray)

/** What the computer's drawing board says back (present.rs / klinkphone.rs). */
object Board {
    /** Page shown, of how many. */
    val page = MutableStateFlow(1 to 1)
    /** What is under that page's ink on the computer, and its lines. */
    val background = MutableSharedFlow<Pair<String, String>>(extraBufferCapacity = 8)
    /** The computer has all the tools, and keeps drawings; an older one has only the pen and the eraser. */
    val rich = MutableStateFlow(false)
    /** Where the board is, sent with each page. */
    internal val cam = MutableSharedFlow<Cam>(extraBufferCapacity = 8)
    /** Where the pad is on the computer's screen. */
    internal val pad = MutableStateFlow(Cam())
    internal val view = MutableStateFlow<View?>(null)
    val picked = MutableStateFlow(0)
    internal val drawings = MutableStateFlow<List<Kept>?>(null)
    /** A colour taken from the computer's screen, to use next. */
    val colour = MutableSharedFlow<Int>(extraBufferCapacity = 1)
    /** The latest screenshot of the computer, and when it came. */
    val screen = MutableStateFlow<Pair<String, Long>?>(null)
    /** A message for the user, with what fills its %s. */
    val messages = MutableSharedFlow<Pair<Int, String>>(extraBufferCapacity = 4)

    fun reset() {
        page.value = 1 to 1; screen.value = null; view.value = null; picked.value = 0; rich.value = false; pad.value = Cam(); drawings.value = null
    }

    fun onLine(line: String) {
        val p = line.split(' ', limit = 3)
        if (p.size < 3) return
        val text = { runCatching { JSONTokener(p[2]).nextValue() as String }.getOrNull() }
        when (p[0]) {
            "draw-page" -> {
                val words = p[2].split(' ')
                words.mapNotNull { it.toIntOrNull() }.takeIf { it.size == 2 }?.let { page.value = it[0] to it[1] }
                // An older computer leaves it out.
                words.getOrNull(2)?.let { background.tryEmit(it to (words.getOrNull(3) ?: "plain")) }
            }
            "draw-board" -> {
                val w = p[2].split(' ', limit = 7)
                val n = w.take(6).mapNotNull { it.toFloatOrNull() }
                if (w.size < 7 || n.size < 6) return
                pad.value = Cam(n[3], n[4], n[5])
                rich.value = true
                cam.tryEmit(Cam(n[0], n[1], n[2]))
            }
            "draw-view" -> {
                val w = p[2].split(' ', limit = 6)
                val n = w.subList(1, minOf(5, w.size)).mapNotNull { it.toFloatOrNull() }
                val path = w.getOrNull(5)?.let { runCatching { JSONTokener(it).nextValue() as String }.getOrNull() }
                // An older picture can arrive after a newer one.
                val made = w[0].toLongOrNull() ?: return
                if (n.size == 4 && path != null && made >= (view.value?.made ?: 0)) view.value = View(path, made, n[0].toInt(), Cam(n[1], n[2], n[3]))
            }
            "draw-selected" -> picked.value = p[2].trim().toIntOrNull() ?: 0
            "draw-drawings" -> runCatching { JSONArray(p[2]) }.getOrNull()?.let { all ->
                drawings.value = (0 until all.length()).map { all.getJSONObject(it) }.map {
                    Kept(it.getString("id"), it.optString("name"), it.optLong("changed"), it.optInt("pages", 1), java.util.Base64.getDecoder().decode(it.optString("thumb")))
                }
            }
            "draw-picked" -> runCatching { android.graphics.Color.parseColor(p[2].trim()) }.getOrNull()?.let { colour.tryEmit(it) }
            "draw-saved" -> messages.tryEmit(R.string.drawing_saved to "")
            "draw-failed" -> text()?.let { messages.tryEmit(R.string.drawing_failed to it) }
            "draw-screen" -> text()?.let { screen.value = it to System.currentTimeMillis() }
        }
    }
}

/** Ink on the phone: fades, stays (then the phone shows the page itself) or is hidden. */
internal val INK = listOf(R.string.fades, R.string.stays, R.string.hidden)
internal const val STAYS = 1
/** Not "ink", which was chosen when nothing but the last strokes could show. */
internal const val INK_KEY = "ink_shown"
internal val FADE_MS = listOf(500L to R.string.half_second, 1000L to R.string.one_second, 2000L to R.string.two_seconds)
private val SIZES = listOf(0.5f to "S", 1f to "M", 2f to "L", 4f to "XL")
private val PALETTE = listOf(0xFFFFD60A, 0xFFFFFFFF, 0xFF111111, 0xFFFF453A, 0xFFFF9F0A, 0xFF30D158, 0xFF0A84FF, 0xFFBF5AF2, 0xFFFF375F).map { it.toInt() }
private val PICKED = Color(0xFF0A84FF)

/** The first four are all an older computer knows. */
private val SHAPES = listOf(
    "line" to R.string.shape_line, "arrow" to R.string.shape_arrow, "rect" to R.string.shape_box, "circle" to R.string.shape_circle,
    "triangle" to R.string.shape_triangle, "diamond" to R.string.shape_diamond, "star" to R.string.shape_star,
)
private val BACKGROUNDS = listOf("none" to R.string.background_screen, "white" to R.string.background_white, "black" to R.string.background_black, "screen" to R.string.background_snapshot)
private val PAPERS = listOf("plain" to R.string.paper_plain, "grid" to R.string.background_grid, "lines" to R.string.paper_lines, "dots" to R.string.paper_dots)

private const val MARKER = "m9 11l-6 6v3h9l3-3m7-5l-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4"
private const val SELECT = "M5 3a2 2 0 0 0-2 2M19 3a2 2 0 0 1 2 2M21 19a2 2 0 0 1-2 2M5 21a2 2 0 0 1-2-2M9 3h1M9 21h1M14 3h1M14 21h1M3 9v1M21 9v1M3 14v1M21 14v1"
private const val ERASER = "M21 21H8a2 2 0 0 1-1.42-.587l-3.994-3.999a2 2 0 0 1 0-2.828l10-10a2 2 0 0 1 2.829 0l5.999 6a2 2 0 0 1 0 2.828L12.834 21m-7.752-9.91l8.828 8.828"
private const val UNDO = "M9 14L4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11"
private const val REDO = "m15 14l5-5l-5-5M20 9H9.5A5.5 5.5 0 0 0 4 14.5A5.5 5.5 0 0 0 9.5 20H13"
private const val TEXT = "M12 4v16M4 7V5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v2M9 20h6"
private const val PIPETTE = "m12 9l-8.414 8.414A2 2 0 0 0 3 18.828v1.344a2 2 0 0 1-.586 1.414A2 2 0 0 1 3.828 21h1.344a2 2 0 0 0 1.414-.586L15 12m3-3l.4.4a1 1 0 1 1-3 3l-3.8-3.8a1 1 0 1 1 3-3l.4.4l3.4-3.4a1 1 0 1 1 3 3zM2 22l.414-.414"
private const val SAVE = "M12 15V3m9 12v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4m4-5l5 5l5-5"
private const val TRASH = "M10 11v6m4-6v6m5-11v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M3 6h18M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"
private val SHAPE_ICONS = mapOf(
    "line" to "M5 19L19 5", "arrow" to "M13 5h6v6m0-6L5 19",
    "rect" to "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z",
    "circle" to "M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0",
    "triangle" to "M12 3L22 20H2z", "diamond" to "M12 2L22 12L12 22L2 12z",
    "star" to "M12 2l2.9 6.6l7.1.7l-5.4 4.7l1.6 7L12 17.3L5.8 21l1.6-7L2 9.300l7.1-.7z",
)

/**
 * A stroke shown on the phone until the computer's picture of the page has it, or until it fades.
 * Points and [widths] are in the page's units; [shape] draws as that shape from first to last point.
 */
private class Ink(val color: Color, val opacity: Float, val shape: String, val fill: Boolean) {
    val points = mutableStateListOf<Offset>()
    val widths = mutableListOf<Float>()
    var end = Long.MAX_VALUE
    /** Which pen-up since the session began ended it. */
    var number = Int.MAX_VALUE
}

private fun hex(c: Int) = String.format("#%06x", c and 0xffffff)

/** [shape] from corner to corner, as the computer draws it (board.rs). */
private fun shapePath(shape: String, a: Offset, b: Offset, width: Float) = Path().apply {
    val box = androidx.compose.ui.geometry.Rect(min(a.x, b.x), min(a.y, b.y), max(a.x, b.x), max(a.y, b.y))
    fun corners(p: List<Offset>) { moveTo(p[0].x, p[0].y); p.drop(1).forEach { lineTo(it.x, it.y) }; close() }
    when (shape) {
        "rect" -> addRect(box)
        "circle" -> addOval(box)
        "triangle" -> corners(listOf(box.topCenter, box.bottomRight, box.bottomLeft))
        "diamond" -> corners(listOf(box.topCenter, box.centerRight, box.bottomCenter, box.centerLeft))
        "star" -> corners(List(10) {
            val t = Math.PI * it / 5 - Math.PI / 2
            val r = if (it % 2 == 0) 0.5f else 0.225f
            box.center + Offset(box.width * r * cos(t).toFloat(), box.height * r * sin(t).toFloat())
        })
        else -> {
            moveTo(a.x, a.y); lineTo(b.x, b.y)
            if (shape == "arrow") {
                val t = atan2(b.y - a.y, b.x - a.x)
                val head = width * 4
                for (d in listOf(-0.45f, 0.45f)) { moveTo(b.x, b.y); lineTo(b.x - head * cos(t + d), b.y - head * sin(t + d)) }
            }
        }
    }
}

private fun DrawScope.ink(s: Ink, alpha: Float) {
    val n = s.points.size
    if (n == 0) return
    fun line(w: Float) = Stroke(w, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val color = s.color.copy(alpha = alpha * s.opacity)
    when (s.shape) {
        "free", "erase" -> {
            val erase = s.shape == "erase"
            val (paint, blend) = if (erase) Color.Black to BlendMode.Clear else color to BlendMode.SrcOver
            fun from(i: Int) = if (i == 0) s.points[0] else (s.points[i - 1] + s.points[i]) / 2f
            fun Path.piece(i: Int) { val to = if (i == n - 1) s.points[i] else (s.points[i] + s.points[i + 1]) / 2f; quadraticTo(s.points[i].x, s.points[i].y, to.x + 0.01f, to.y) }
            // One path where it is all the same width, as overlapping see-through pieces would show.
            if (s.widths.all { it == s.widths[0] }) drawPath(Path().apply { moveTo(s.points[0].x, s.points[0].y); for (i in 0 until n) piece(i) }, paint, style = line(s.widths[0]), blendMode = blend)
            else for (i in 0 until n) drawPath(Path().apply { from(i).let { moveTo(it.x, it.y) }; piece(i) }, paint, style = line(s.widths[i]), blendMode = blend)
        }
        "lasso" -> drawPath(Path().apply { moveTo(s.points[0].x, s.points[0].y); s.points.forEach { lineTo(it.x, it.y) } }, PICKED,
            style = Stroke(s.widths[0], pathEffect = PathEffect.dashPathEffect(floatArrayOf(s.widths[0] * 5, s.widths[0] * 4))))
        else -> {
            val path = shapePath(s.shape, s.points.first(), s.points.last(), s.widths[0])
            if (s.fill && s.shape != "line" && s.shape != "arrow") drawPath(path, color)
            drawPath(path, color, style = line(s.widths[0]))
        }
    }
}

/** A new PNG for the computer to put on the board. The core reads it once its command is up, so each has its own name. */
private fun png(context: Context, bmp: Bitmap): File {
    val dir = File(context.cacheDir, "board").apply { mkdirs() }
    dir.listFiles()?.filter { System.currentTimeMillis() - it.lastModified() > 3_600_000 }?.forEach { it.delete() }
    return File.createTempFile("put", ".png", dir).also { f -> f.outputStream().use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) } }
}

/** Text in the chosen colour, [TEXT_SCALE] times as large as it is shown, to stay sharp. */
private fun textPicture(text: String, color: Int, size: Float): Bitmap {
    val paint = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
        this.color = color; textSize = 44f * size * TEXT_SCALE; typeface = Typeface.DEFAULT_BOLD
    }
    val lines = text.trim().lines()
    val w = (lines.maxOf { paint.measureText(it) }.roundToInt() + 4).coerceIn(1, 4000)
    val h = ((paint.fontSpacing * lines.size).roundToInt() + 4).coerceAtMost(4000)
    val bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
    val canvas = android.graphics.Canvas(bmp)
    lines.forEachIndexed { i, l -> canvas.drawText(l, 2f, 2f - paint.ascent() + i * paint.fontSpacing, paint) }
    return bmp
}

private const val TEXT_SCALE = 2
private const val MAX_PICTURE = 1800
private const val MAX_PAGES = 200

/**
 * The drawing board: the phone is the pad and shows the page, the computer shows it over its screen
 * or on a board without edges. The drawings are kept on the computer.
 */
@Composable
internal fun DrawScreen(id: String, onBack: () -> Unit) {
    val context = LocalContext.current
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    val prefs = remember { context.getSharedPreferences("draw-$id", Context.MODE_PRIVATE) }
    fun save(k: String, v: Any) = prefs.edit().apply { when (v) { is Boolean -> putBoolean(k, v); is Int -> putInt(k, v); is String -> putString(k, v) } }.apply()
    var pen by remember { mutableStateOf(prefs.getBoolean("pen", false)) }
    var inkMode by remember { mutableIntStateOf(prefs.getInt(INK_KEY, STAYS).coerceIn(0, INK.lastIndex)) }
    var fadeAfter by remember { mutableIntStateOf(prefs.getInt("fade_after", 1).coerceIn(0, FADE_MS.lastIndex)) }
    var fingersMove by remember { mutableStateOf(prefs.getBoolean("pen_fingers", true)) }
    // "pen", "marker", "shape", "eraser" or "select"
    var tool by remember { mutableStateOf("pen") }
    var color by remember { mutableIntStateOf(prefs.getInt("color", PALETTE[0])) }
    var markerColor by remember { mutableIntStateOf(prefs.getInt("marker_color", PALETTE[0])) }
    var recent by remember { mutableStateOf(prefs.getString("recent", "")!!.split(',').mapNotNull { it.toIntOrNull() }) }
    var size by remember { mutableIntStateOf(prefs.getInt("size", 1).coerceIn(0, SIZES.lastIndex)) }
    var markerSize by remember { mutableIntStateOf(prefs.getInt("marker_size", 1).coerceIn(0, SIZES.lastIndex)) }
    var eraserSize by remember { mutableIntStateOf(prefs.getInt("eraser_size", 1).coerceIn(0, SIZES.lastIndex)) }
    var opacity by remember { mutableIntStateOf(prefs.getInt("opacity", 100).coerceIn(5, 100)) }
    var markerOpacity by remember { mutableIntStateOf(prefs.getInt("marker_opacity", 40).coerceIn(5, 100)) }
    var shape by remember { mutableStateOf(prefs.getString("shape", "rect")!!.takeIf { it in SHAPE_ICONS } ?: "rect") }
    var fill by remember { mutableStateOf(prefs.getBoolean("fill", false)) }
    var whole by remember { mutableStateOf(prefs.getBoolean("whole", true)) }
    var background by remember { mutableStateOf("none") }
    var paper by remember { mutableStateOf("plain") }
    var projected by remember { mutableStateOf(false) }
    var sheet by remember { mutableStateOf<String?>(null) }
    var mixing by remember { mutableStateOf(false) }
    var tapFor by remember { mutableStateOf<String?>(null) } // "text" or "pick": the next tap places it
    var writing by remember { mutableStateOf(false) }
    var text by remember { mutableStateOf("") }
    var clearing by remember { mutableStateOf(false) }
    var browsing by remember { mutableStateOf(false) }
    var importing by remember { mutableStateOf<String?>(null) }
    var zoom by remember { mutableFloatStateOf(1f) }
    var pan by remember { mutableStateOf(Offset.Zero) }
    var padSize by remember { mutableStateOf(IntSize.Zero) }
    var full by remember { mutableStateOf(false) }
    var touched by remember { mutableStateOf(false) }
    val ink = remember { mutableStateListOf<Ink>() }
    var ups by remember { mutableIntStateOf(0) }
    /** Counts the sessions: a lost connection begins another. */
    var session by remember { mutableIntStateOf(0) }
    var now by remember { mutableLongStateOf(0L) }
    var backdrop by remember { mutableStateOf<ImageBitmap?>(null) }
    var shown by remember { mutableStateOf<Pair<ImageBitmap, Cam>?>(null) }
    val page by Board.page.collectAsState()
    val shot by Board.screen.collectAsState()
    /** The computer has all the tools, and keeps drawings. */
    val rich by Board.rich.collectAsState()
    val pad by Board.pad.collectAsState()
    val picked by Board.picked.collectAsState()

    fun plain() = background == "white" || background == "black"
    /** A white or black board has no edges: two fingers move the board itself. */
    fun canvas() = rich && plain()
    /** The phone shows the page as the computer draws it. */
    fun mirror() = rich && (inkMode == STAYS || tool == "select")
    fun keep() = when { mirror() || inkMode == STAYS -> Long.MAX_VALUE; inkMode == 0 -> FADE_MS[fadeAfter].first; else -> 0L }
    fun board(args: String) = Link.send("draw-board $id $args")
    fun ground() = board("background $background" + if (plain() && paper != "plain") " $paper" else "")
    fun camera() { if (canvas()) board("camera ${num(zoom)} ${num(pan.x)} ${num(pan.y)}") }
    fun begin() {
        val dpi = context.resources.displayMetrics.densityDpi
        ups = 0
        if (padSize != IntSize.Zero) Link.send("draw-start $id ${padSize.width} ${padSize.height} $dpi $dpi")
    }
    fun choose(c: Int) {
        if (tool == "marker") { markerColor = c; save("marker_color", c) } else { color = c; save("color", c); if (tool == "eraser" || tool == "select") tool = "pen" }
        if (c !in PALETTE) { recent = (listOf(c) + recent - PALETTE.toSet()).distinct().take(8); save("recent", recent.joinToString(",")) }
    }
    /** Puts a picture in the middle of what shows, [width] wide there, and picks it, to be moved and resized. */
    fun put(file: File, width: Float, height: Float) {
        val corner = Offset((padSize.width - width) / 2, (padSize.height - height) / 2)
        val (at, w) = if (canvas()) corner to width else (corner - pan) / zoom to width / zoom
        board("image ${num(at.x)} ${num(at.y)} ${num(w)} ${file.path}")
        if (rich) { board("select top"); tool = "select" }
        sheet = null
    }

    DisposableEffect(Unit) { Board.reset(); onDispose { Link.send("draw-end $id") } }
    // Writing a text must not change the pad's size.
    DisposableEffect(Unit) {
        val window = (context as Activity).window
        val before = window.attributes.softInputMode
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING)
        onDispose { window.setSoftInputMode(before) }
    }
    DisposableEffect(full) {
        val window = (context as Activity).window
        getInsetsController(window, view).apply {
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            if (full) hide(WindowInsetsCompat.Type.systemBars()) else show(WindowInsetsCompat.Type.systemBars())
        }
        onDispose { WindowCompat.getInsetsController(window, view).show(WindowInsetsCompat.Type.systemBars()) }
    }
    LaunchedEffect(Unit) { Board.messages.collect { (text, detail) -> Toast.makeText(context, context.getString(text, detail), Toast.LENGTH_SHORT).show() } }
    // Each page has its own background, and its own place.
    LaunchedEffect(Unit) { Board.background.collect { (b, p) -> background = b; if (b == "white" || b == "black") paper = p } }
    LaunchedEffect(Unit) { Board.cam.collect { c -> if (plain()) { zoom = c.s; pan = Offset(c.x, c.y) } } }
    LaunchedEffect(Unit) { Board.colour.collect { choose(it); sheet = "color" } }
    LaunchedEffect(Unit) {
        Board.view.collect { v ->
            if (v == null) { shown = null; return@collect }
            val picture = withContext(Dispatchers.IO) { BitmapFactory.decodeFile(v.path)?.asImageBitmap() } ?: return@collect
            shown = picture to v.cam
            if (mirror()) ink.removeAll { it.number <= v.strokes }
        }
    }
    // The connection came back: the computer kept the drawing when it went.
    LaunchedEffect(Unit) {
        Link.events.collect { line ->
            if (line.startsWith("connected $id ") && (ups > 0 || shown != null)) { begin(); if (rich) board("open last"); session++ }
        }
    }
    val style = when (tool) {
        "marker" -> "style ${hex(markerColor)} ${SIZES[markerSize].first} free ${markerOpacity / 100f} marker"
        "shape" -> "style ${hex(color)} ${SIZES[size].first} $shape ${opacity / 100f}" + if (fill) " fill" else ""
        "eraser" -> "style ${hex(color)} ${SIZES[eraserSize].first} free 1" + if (whole) " whole" else ""
        "select" -> "style ${hex(color)} 1 free 1 select"
        // The other end of a pen erases while it draws.
        else -> "style ${hex(color)} ${SIZES[size].first} free ${opacity / 100f}" + if (whole) " whole" else ""
    }
    LaunchedEffect(style, session, padSize) { board(style) }
    LaunchedEffect(mirror(), rich, session, padSize) { if (rich) board(if (mirror()) "watch" else "watch off"); if (!mirror()) shown = null }
    // The computer's screen under the pad: a new screenshot as soon as the last one is in.
    LaunchedEffect(projected) { if (projected) board("capture") else backdrop = null }
    LaunchedEffect(shot) {
        val (path, _) = shot ?: return@LaunchedEffect
        if (!projected) return@LaunchedEffect
        backdrop = withContext(Dispatchers.IO) { BitmapFactory.decodeFile(path)?.asImageBitmap() } ?: backdrop
        delay(400)
        if (projected) board("capture")
    }
    LaunchedEffect(ink.size, keep()) {
        while (ink.isNotEmpty() && keep() != Long.MAX_VALUE) {
            withFrameMillis { now = System.currentTimeMillis() }
            ink.removeAll { it.end != Long.MAX_VALUE && now - it.end > keep() }
        }
    }
    val picture = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) scope.launch {
            val made = withContext(Dispatchers.IO) { runCatching { Clips.read(context, uri, MAX_PICTURE).let { Triple(png(context, it), it.width, it.height) } }.getOrNull() }
            if (made == null) return@launch Toast.makeText(context, R.string.picture_failed, Toast.LENGTH_SHORT).show()
            val (file, w, h) = made
            val s = min(padSize.width * 0.7f / w, padSize.height * 0.5f / h)
            put(file, w * s, h * s)
        }
    }
    val document = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) scope.launch {
            sheet = null
            val done = withContext(Dispatchers.IO) {
                runCatching {
                    PdfRenderer(context.contentResolver.openFileDescriptor(uri, "r")!!).use { pdf ->
                        val pages = min(pdf.pageCount, MAX_PAGES)
                        board("new"); board("background white")
                        fileName(context, uri)?.let { board("rename current ${it.removeSuffix(".pdf")}") }
                        for (i in 0 until pages) {
                            importing = "${i + 1} / $pages"
                            val (bmp, s) = pdf.openPage(i).use { p ->
                                val sharp = MAX_PICTURE / max(p.width, p.height).toFloat()
                                val bmp = Bitmap.createBitmap((p.width * sharp).roundToInt().coerceAtLeast(1), (p.height * sharp).roundToInt().coerceAtLeast(1), Bitmap.Config.ARGB_8888)
                                bmp.eraseColor(android.graphics.Color.WHITE)
                                p.render(bmp, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                                bmp to min(padSize.width / bmp.width.toFloat(), padSize.height / bmp.height.toFloat())
                            }
                            if (i > 0) board("page new")
                            board("image ${num((padSize.width - bmp.width * s) / 2)} ${num((padSize.height - bmp.height * s) / 2)} ${num(bmp.width * s)} ${png(context, bmp).path} locked")
                        }
                        board("page 1")
                    }
                }.isSuccess
            }
            importing = null
            if (!done) Toast.makeText(context, R.string.document_failed, Toast.LENGTH_SHORT).show()
        }
    }

    @Composable
    fun Tool(icon: String, label: String, on: Boolean = false, tint: Color? = null, onClick: () -> Unit) = Box(
        Modifier.size(44.dp).clip(RoundedCornerShape(14.dp)).background(if (on) Fg else Color.Transparent)
            .clickable(onClick = onClick).semantics { contentDescription = label; selected = on },
        contentAlignment = Alignment.Center,
    ) { Glyph(icon, tint ?: if (on) Bg else Fg, 22.dp) }

    /** Takes a tool; its options open with a second tap. */
    fun take(name: String, options: String?, atOnce: Boolean = false) {
        sheet = if (options != null && sheet != options && (tool == name || atOnce)) options else null
        tool = name; tapFor = null
    }

    @Composable
    fun Tools() {
        Tool(Icons.PEN, stringResource(R.string.pen), tool == "pen") { take("pen", "color") }
        if (rich) Tool(MARKER, stringResource(R.string.highlighter), tool == "marker") { take("marker", "color") }
        Tool(SHAPE_ICONS.getValue(shape), stringResource(R.string.shapes), tool == "shape") { take("shape", "shape", atOnce = true) }
        Tool(ERASER, stringResource(R.string.eraser), tool == "eraser") { take("eraser", if (rich) "eraser" else null) }
        if (rich) Tool(SELECT, stringResource(R.string.select), tool == "select") { take("select", null) }
        Tool(Icons.PLUS, stringResource(R.string.add), sheet == "add") { sheet = if (sheet == "add") null else "add" }
        Box(
            Modifier.size(44.dp).clip(RoundedCornerShape(14.dp)).background(if (sheet == "color") Raised else Color.Transparent)
                .clickable { sheet = if (sheet == "color") null else "color" }.describe(stringResource(R.string.colour_and_size)),
            contentAlignment = Alignment.Center,
        ) {
            Box(Modifier.size((18 + 4 * if (tool == "marker") markerSize else size).dp).clip(CircleShape).background(Color(if (tool == "marker") markerColor else color)).border(1.5.dp, Line, CircleShape))
        }
    }

    @Composable
    fun Pages() {
        Tool(Icons.PREVIOUS, stringResource(R.string.previous), tint = if (page.first > 1) Fg else Muted) { if (page.first > 1) { board("page previous"); ink.clear() } }
        Text("${page.first}/${page.second}", color = Fg, fontSize = 14.sp, fontFamily = FontFamily.Monospace)
        if (page.first < page.second) Tool(Icons.NEXT, stringResource(R.string.next)) { board("page next"); ink.clear() }
        else Tool(Icons.PLUS, stringResource(R.string.new_page)) { board("page new"); ink.clear() }
    }

    @Composable
    fun Actions() {
        if (rich) Tool(Icons.FOLDER, stringResource(R.string.drawings)) { Board.drawings.value = null; board("list"); browsing = true; sheet = null }
        Tool(UNDO, stringResource(R.string.undo)) { board("undo"); if (!mirror()) ink.removeLastOrNull() }
        Tool(REDO, stringResource(R.string.redo)) { board("redo") }
        Tool(Icons.MORE, stringResource(R.string.more), on = sheet == "more") { sheet = if (sheet == "more") null else "more" }
    }

    @Composable
    fun Tablet(modifier: Modifier) = BoxWithConstraints(modifier.background(Bg).clipToBounds()) {
        val density = LocalDensity.current
        val w = with(density) { maxWidth.toPx() }.roundToInt()
        val h = with(density) { maxHeight.toPx() }.roundToInt()
        DisposableEffect(w, h) { padSize = IntSize(w, h); begin(); zoom = 1f; pan = Offset.Zero; onDispose {} }
        val dots = Line
        fun clampPan(p: Offset, z: Float) = if (canvas()) p else Offset(p.x.coerceIn(w - w * z, 0f), p.y.coerceIn(h - h * z, 0f))
        fun toPage(p: Offset) = (p - pan) / zoom
        /** As wide as on the computer, which draws in its screen's pixels. */
        fun width(pressure: Float): Float {
            val (base, of) = when (tool) {
                "marker" -> 22f to SIZES[markerSize].first
                "shape" -> 5f to SIZES[size].first
                "eraser" -> 28f to SIZES[eraserSize].first.coerceAtLeast(1f)
                "select" -> 2f to 1f
                else -> 1.5f + 5 * pressure.coerceIn(0.1f, 1f) to SIZES[size].first
            }
            return base * of * pad.s.coerceIn(0.5f, 4f) / pad.s / if (canvas()) zoom else 1f
        }
        Canvas(Modifier.fillMaxSize().pointerInput(id, w, h) {
            var drawing = false
            var gesture = false
            var sent = 0L
            awaitPointerEventScope {
                fun lift() {
                    if (drawing) {
                        Link.send("draw-up $id")
                        ups++
                        now = System.currentTimeMillis()
                        ink.lastOrNull()?.takeIf { it.end == Long.MAX_VALUE }?.let { it.end = now; it.number = ups }
                    }
                    drawing = false
                }
                while (true) {
                    val e = awaitPointerEvent()
                    touched = true
                    val stylus = e.changes.firstOrNull { it.type == PointerType.Stylus || it.type == PointerType.Eraser }
                    if (stylus != null && !pen) { pen = true; save("pen", true) }
                    val fingers = e.changes.filter { it.type == PointerType.Touch && it.pressed }
                    // Two fingers zoom and move the pad, or the board where it has no edges.
                    if (fingers.size >= 2) {
                        lift()
                        gesture = true
                        val c = e.calculateCentroid(useCurrent = true)
                        val nz = (zoom * e.calculateZoom()).let { if (canvas()) it.coerceIn(0.1f, 16f) else it.coerceIn(1f, 8f) }
                        pan = clampPan(c - (c - pan) * (nz / zoom) + e.calculatePan(), nz)
                        zoom = nz
                        val t = System.currentTimeMillis()
                        if (t - sent > 40) { sent = t; camera() }
                        e.changes.forEach { it.consume() }
                        continue
                    }
                    if (gesture) {
                        if (e.changes.none { it.pressed }) { gesture = false; camera() }
                        e.changes.forEach { it.consume() }
                        continue
                    }
                    // Text or a picked colour goes where the next tap lands.
                    tapFor?.let { what ->
                        e.changes.firstOrNull { !it.pressed && it.previousPressed }?.let { up ->
                            val q = if (canvas()) up.position else toPage(up.position)
                            if (what == "pick") board("pick ${num(q.x)} ${num(q.y)}")
                            else if (text.isNotBlank()) textPicture(text, color, SIZES[size].first).let { board("image ${num(q.x)} ${num(q.y)} ${num(it.width / TEXT_SCALE.toFloat())} ${png(context, it).path}") }
                            tapFor = null
                        }
                        e.changes.forEach { it.consume() }
                        continue
                    }
                    val drawer: PointerInputChange?
                    val hover: PointerInputChange?
                    if (pen) {
                        drawer = stylus?.takeIf { it.pressed }
                        hover = if (drawer == null) stylus ?: fingers.firstOrNull()?.takeIf { fingersMove } else null
                    } else {
                        drawer = fingers.firstOrNull()
                        hover = null
                    }
                    fun at(p: Offset) = (if (canvas()) p else toPage(p)).let { "${num(it.x)} ${num(it.y)}" }
                    if (drawer != null) {
                        if (!drawing) sheet = null
                        val erase = tool == "eraser" || drawer.type == PointerType.Eraser
                        val pressure = if (drawer.type == PointerType.Touch) 1f else drawer.pressure
                        // Fast strokes have more points than frames; all of them make them round.
                        val points = (if (drawing) drawer.historical.map { it.position } else emptyList()) + drawer.position
                        for (p in points) Link.send("${if (erase) "draw-erase" else "draw-pen"} $id ${at(p)} ${num(pressure)}")
                        if (keep() != 0L) {
                            if (!drawing) ink += when {
                                erase -> Ink(Color.Black, 1f, if (whole && rich) "nothing" else "erase", false)
                                tool == "select" -> Ink(PICKED, 1f, "lasso", false)
                                tool == "marker" -> Ink(Color(markerColor), markerOpacity / 100f, "free", false)
                                else -> Ink(Color(color), if (rich) opacity / 100f else 1f, if (tool == "shape") shape else "free", fill && rich)
                            }
                            ink.lastOrNull()?.let { s -> for (p in points) { s.widths += width(pressure); s.points += toPage(p) } }
                        }
                        drawing = true
                    } else {
                        lift()
                        hover?.let { Link.send("draw-hover $id ${at(it.position)}") }
                    }
                    e.changes.forEach { it.consume() }
                }
            }
        }) {
            val img = backdrop
            if (plain() && (img == null || rich)) {
                val black = background == "black"
                drawRect(if (black) Color(0xFF111111) else Color.White)
                if (paper != "plain") {
                    // The computer's lines (board.rs): every 45 pixels of its screen, from its corner.
                    val line = if (black) Color(0xFF3A404A) else Color(0xFFCDD7E6)
                    var step = 45f * zoom
                    while (step < 9f) step *= 2
                    step /= pad.s
                    val origin = pan + Offset(-pad.x, -pad.y) / pad.s * zoom
                    fun steps(from: Float, to: Int) = generateSequence(from.mod(step)) { it + step }.takeWhile { it < to }
                    if (paper == "grid") for (x in steps(origin.x, w)) drawLine(line, Offset(x, 0f), Offset(x, h.toFloat()))
                    if (paper != "dots") for (y in steps(origin.y, h)) drawLine(line, Offset(0f, y), Offset(w.toFloat(), y))
                    else for (y in steps(origin.y, h)) for (x in steps(origin.x, w)) drawCircle(line, max(step / 16, 1.5f), Offset(x, y))
                }
            } else withTransform({ translate(pan.x, pan.y); scale(zoom, zoom, Offset.Zero) }) {
                if (img != null) {
                    // The part of the computer's screen this pad covers (the same fit the computer uses).
                    val s = min(img.width / w.toFloat(), img.height / h.toFloat())
                    val (sw, sh) = (w * s).roundToInt() to (h * s).roundToInt()
                    drawImage(img, IntOffset((img.width - sw) / 2, (img.height - sh) / 2), IntSize(sw, sh), IntOffset.Zero, IntSize(w, h))
                } else {
                    // Ink as dark or as light as the pad would not show on it.
                    if (abs(Color(if (tool == "marker") markerColor else color).luminance() - Bg.luminance()) < 0.05f) drawRect(Color(0xFF77797F))
                    val step = 22.dp.toPx()
                    var gx = step / 2
                    while (gx < w) { var gy = step / 2; while (gy < h) { drawCircle(dots, 1.dp.toPx() / zoom, Offset(gx, gy)); gy += step }; gx += step }
                }
            }
        }
        // The ink on its own layer, so the eraser clears ink and not what is under it.
        Canvas(Modifier.fillMaxSize().graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }) {
            shown?.let { (img, cam) ->
                // Drawn for where the board was then; it may have been moved since.
                val s = zoom / cam.s
                withTransform({ translate(pan.x - cam.x * s, pan.y - cam.y * s); scale(s, s, Offset.Zero) }) {
                    drawImage(img, IntOffset.Zero, IntSize(img.width, img.height), IntOffset.Zero, IntSize(w, h), filterQuality = FilterQuality.Medium)
                }
            }
            withTransform({ translate(pan.x, pan.y); scale(zoom, zoom, Offset.Zero) }) {
                val keep = keep()
                for (s in ink) {
                    if (s.shape == "nothing" || (s.shape == "lasso" && picked > 0)) continue
                    ink(s, if (s.end == Long.MAX_VALUE || keep == Long.MAX_VALUE) 1f else (1f - (now - s.end).toFloat() / keep).coerceIn(0f, 1f))
                }
            }
        }
        val hint = when {
            importing != null -> importing
            tapFor == "text" -> stringResource(R.string.tap_for_text)
            tapFor == "pick" -> stringResource(R.string.tap_for_colour)
            tool == "select" && picked == 0 -> stringResource(R.string.hint_select)
            !touched -> if (pen) stringResource(R.string.hint_pen) else stringResource(R.string.hint_finger)
            else -> null
        }
        if (hint != null) Chip(hint, Modifier.align(Alignment.TopCenter).padding(top = 14.dp))
        if (zoom !in 0.99f..1.01f || (canvas() && pan.getDistance() > 1f)) Chip("${(zoom * 100).roundToInt()} %", Modifier.align(Alignment.TopEnd).padding(12.dp)) { zoom = 1f; pan = Offset.Zero; camera() }
        if (picked > 0) Row(
            Modifier.align(Alignment.BottomCenter).padding(bottom = 14.dp).clip(RoundedCornerShape(18.dp)).background(Raised).border(1.dp, Line, RoundedCornerShape(18.dp)).padding(4.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Tool(Icons.COPY, stringResource(R.string.duplicate)) { board("select copy") }
            Tool(TRASH, stringResource(R.string.delete)) { board("select delete") }
            Tool(Icons.CHECK, stringResource(R.string.done)) { board("select none"); tool = "pen" }
        }
    }

    @Composable
    fun Choice(title: String, labels: List<String>, chosen: Int, onPick: (Int) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(title, color = Muted, fontFamily = FontFamily.Monospace, fontSize = 10.sp, letterSpacing = spacing(1.2.sp))
        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Surface).border(1.dp, Line, RoundedCornerShape(14.dp)).padding(4.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            labels.forEachIndexed { i, l ->
                val on = i == chosen
                Box(Modifier.weight(1f).height(36.dp).clip(RoundedCornerShape(10.dp)).background(if (on) Fg else Color.Transparent).clickable { onPick(i) },
                    contentAlignment = Alignment.Center) {
                    Text(l, color = if (on) Bg else Muted, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1)
                }
            }
        }
    }

    @Composable
    fun Action(icon: String, label: String, modifier: Modifier, on: Boolean = false, onClick: () -> Unit) = Column(
        modifier.height(64.dp).clip(RoundedCornerShape(14.dp)).background(if (on) Fg else Surface).border(1.dp, if (on) Fg else Line, RoundedCornerShape(14.dp)).clickable(onClick = onClick),
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
    ) {
        Glyph(icon, if (on) Bg else Fg, 20.dp)
        Text(label, color = if (on) Bg else Fg, fontSize = 11.sp, fontWeight = FontWeight.Medium, maxLines = 1)
    }

    @Composable
    fun Switch(label: String, on: Boolean, onChange: (Boolean) -> Unit) = Row(
        Modifier.fillMaxWidth().toggleable(on, role = Role.Switch, onValueChange = onChange), verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, color = Fg, fontSize = 14.sp, modifier = Modifier.weight(1f))
        ToggleMark(on)
    }

    @Composable
    fun Level(label: String, value: Float, range: ClosedFloatingPointRange<Float>, track: Color, onDone: () -> Unit, onChange: (Float) -> Unit) = Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(label, color = Muted, fontSize = 13.sp, modifier = Modifier.width(92.dp))
        Slider(value, onChange, Modifier.weight(1f).height(36.dp).describe(label), valueRange = range, onValueChangeFinished = onDone,
            colors = SliderDefaults.colors(thumbColor = Fg, activeTrackColor = track, inactiveTrackColor = Line))
    }

    @Composable
    fun Swatch(c: Int, current: Int) = Box(
        Modifier.size(30.dp).clip(CircleShape).background(Color(c)).border(if (c == current) 3.dp else 1.dp, if (c == current) Accent else Line, CircleShape)
            .clickable { choose(c) }.semantics { contentDescription = hex(c); selected = c == current },
    )

    @Composable
    fun Sheet(modifier: Modifier) = Column(
        modifier.background(Bg).border(1.dp, Line).verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        when (sheet) {
            "color" -> {
                val marker = tool == "marker"
                val current = if (marker) markerColor else color
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) { for (c in PALETTE) Swatch(c, current) }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    // Any colour
                    Box(Modifier.size(30.dp).clip(CircleShape).background(Brush.sweepGradient(List(7) { Color.hsv(it * 60f % 360f, 1f, 1f) }))
                        .border(if (mixing) 3.dp else 1.dp, if (mixing) Accent else Line, CircleShape).clickable { mixing = !mixing }.describe(stringResource(R.string.custom_colour)))
                    for (c in recent.take(6)) Swatch(c, current)
                    Spacer(Modifier.weight(1f))
                    Tool(PIPETTE, stringResource(R.string.from_computer_screen)) { tapFor = "pick"; sheet = null }
                }
                if (mixing) Column {
                    val hsv = remember(marker) { FloatArray(3).also { android.graphics.Color.colorToHSV(current, it) }.toList().toMutableStateList() }
                    val mixed = android.graphics.Color.HSVToColor(floatArrayOf(hsv[0], hsv[1], hsv[2]))
                    fun set(i: Int, v: Float) { hsv[i] = v; val c = android.graphics.Color.HSVToColor(floatArrayOf(hsv[0], hsv[1], hsv[2])); if (marker) markerColor = c else color = c }
                    Level(stringResource(R.string.hue), hsv[0], 0f..360f, Color(mixed), { choose(mixed) }) { set(0, it) }
                    Level(stringResource(R.string.saturation), hsv[1], 0f..1f, Color(mixed), { choose(mixed) }) { set(1, it) }
                    Level(stringResource(R.string.brightness), hsv[2], 0f..1f, Color(mixed), { choose(mixed) }) { set(2, it) }
                }
                Choice(stringResource(R.string.size_heading), SIZES.map { it.second }, if (marker) markerSize else size) { if (marker) { markerSize = it; save("marker_size", it) } else { size = it; save("size", it) } }
                if (rich) Level(stringResource(R.string.opacity), (if (marker) markerOpacity else opacity).toFloat(), 5f..100f, Color(current), { save("opacity", opacity); save("marker_opacity", markerOpacity) }) {
                    if (marker) markerOpacity = it.roundToInt() else opacity = it.roundToInt()
                }
            }
            "eraser" -> {
                Choice(stringResource(R.string.erases_heading), listOf(stringResource(R.string.whole_strokes), stringResource(R.string.touched_part)), if (whole) 0 else 1) { whole = it == 0; save("whole", whole) }
                Choice(stringResource(R.string.size_heading), SIZES.drop(1).map { it.second }, (eraserSize - 1).coerceAtLeast(0)) { eraserSize = it + 1; save("eraser_size", it + 1) }
            }
            "shape" -> {
                for (row in (if (rich) SHAPES else SHAPES.take(4)).chunked(4)) Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    for ((key, label) in row) Action(SHAPE_ICONS.getValue(key), stringResource(label), Modifier.weight(1f), shape == key) { shape = key; save("shape", key); sheet = null }
                    repeat(4 - row.size) { Spacer(Modifier.weight(1f)) }
                }
                if (rich) Switch(stringResource(R.string.filled), fill) { fill = it; save("fill", it) }
            }
            "add" -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Action(TEXT, stringResource(R.string.text), Modifier.weight(1f)) { writing = true; sheet = null }
                Action(Icons.MEDIA, stringResource(R.string.picture), Modifier.weight(1f)) { sheet = null; picture.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }
                if (rich) Action(Icons.FILE, "PDF", Modifier.weight(1f)) { sheet = null; document.launch(arrayOf("application/pdf")) }
            }
            "more" -> {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Action(SAVE, stringResource(R.string.save_picture), Modifier.weight(1f)) { board("save") }
                    Action(Icons.MONITOR, if (projected) stringResource(R.string.hide_screen) else stringResource(R.string.show_screen), Modifier.weight(1f)) { projected = !projected }
                    Action(Icons.FULLSCREEN, stringResource(R.string.full_screen), Modifier.weight(1f), full) { full = !full; sheet = null }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Action(TRASH, stringResource(R.string.clear), Modifier.weight(1f)) { board("clear"); ink.clear() }
                    Action(Icons.CLOSE, stringResource(R.string.delete_page), Modifier.weight(1f)) { clearing = true }
                }
                Choice(stringResource(R.string.background_heading), BACKGROUNDS.map { stringResource(it.second) }, BACKGROUNDS.indexOfFirst { it.first == background }) {
                    background = BACKGROUNDS[it].first
                    zoom = 1f; pan = Offset.Zero
                    ground()
                    // A snapshot is drawn on; show it here too.
                    projected = background == "screen"
                }
                // Over white or black; the computer's own screen takes no lines.
                if (plain()) (if (rich) PAPERS else PAPERS.take(2)).let { papers ->
                    Choice(stringResource(R.string.paper_heading), papers.map { stringResource(it.second) }, papers.indexOfFirst { it.first == paper }) { paper = papers[it].first; ground() }
                }
                Choice(stringResource(R.string.draw_with_heading), listOf(stringResource(R.string.finger), stringResource(R.string.pen)), if (pen) 1 else 0) { pen = it == 1; save("pen", pen) }
                if (pen) Choice(stringResource(R.string.pen_fingers_heading), listOf(stringResource(R.string.move_pointer), stringResource(R.string.ignored)), if (fingersMove) 0 else 1) {
                    fingersMove = it == 0; save("pen_fingers", fingersMove)
                }
                Choice(stringResource(R.string.ink_heading), INK.map { stringResource(it) }, inkMode) { inkMode = it; save(INK_KEY, it); ink.clear() }
                if (inkMode == 0) Choice(stringResource(R.string.fades_after_heading), FADE_MS.map { stringResource(it.second) }, fadeAfter) { fadeAfter = it; save("fade_after", it) }
            }
        }
    }

    BackHandler(sheet != null || browsing) { if (browsing) browsing = false else sheet = null }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val maxSheet = maxHeight * 0.55f
        if (maxWidth > maxHeight) Row(Modifier.fillMaxSize()) {
            Column(Modifier.width(56.dp).fillMaxHeight().verticalScroll(rememberScrollState()).padding(vertical = 8.dp),
                horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) { Tool(Icons.BACK, stringResource(R.string.back), onClick = onBack); Tools() }
            Tablet(Modifier.weight(1f).fillMaxHeight())
            if (sheet != null) Sheet(Modifier.width(340.dp).fillMaxHeight())
            Column(Modifier.width(56.dp).fillMaxHeight().verticalScroll(rememberScrollState()).padding(vertical = 8.dp),
                horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) { Actions(); Pages() }
        }
        // Portrait: the tools sit at the bottom, under the thumb, with their panel above them.
        else Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().padding(4.dp), verticalAlignment = Alignment.CenterVertically) {
                Tool(Icons.BACK, stringResource(R.string.back), onClick = onBack)
                Pages()
                Spacer(Modifier.weight(1f))
                Actions()
            }
            // The panel covers the pad's lower part, so the pad keeps its size.
            Box(Modifier.weight(1f).fillMaxWidth()) {
                Tablet(Modifier.fillMaxSize())
                if (sheet != null) Sheet(Modifier.align(Alignment.BottomCenter).fillMaxWidth().heightIn(max = maxSheet))
            }
            Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) { Tools() }
        }
        if (browsing) Drawings(::board, onClose = { browsing = false }) { ink.clear(); sheet = null; if (tool == "select") tool = "pen" }
    }

    if (writing) Ask(stringResource(R.string.text), text, if (rich) stringResource(R.string.add) else stringResource(R.string.place), lines = true, onDismiss = { writing = false }) {
        writing = false
        text = it
        if (it.isNotBlank()) {
            if (!rich) tapFor = "text"
            else textPicture(it, color, SIZES[size].first).let { b -> put(png(context, b), b.width / TEXT_SCALE.toFloat(), b.height / TEXT_SCALE.toFloat()); text = "" }
        }
    }
    if (clearing) Sure(stringResource(R.string.delete_page), onDismiss = { clearing = false }) { clearing = false; board("page delete"); ink.clear() }
}

/** The name a document has where it was picked. */
private fun fileName(context: Context, uri: android.net.Uri): String? =
    context.contentResolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }

/** The drawings kept on the computer. */
@Composable
private fun Drawings(board: (String) -> Unit, onClose: () -> Unit, onOther: () -> Unit) {
    val all by Board.drawings.collectAsState()
    var menu by remember { mutableStateOf<String?>(null) }
    var naming by remember { mutableStateOf<Kept?>(null) }
    var deleting by remember { mutableStateOf<Kept?>(null) }
    val context = LocalContext.current
    fun title(d: Kept) = d.name.ifBlank { android.text.format.DateUtils.getRelativeDateTimeString(context, d.changed, android.text.format.DateUtils.MINUTE_IN_MILLIS, android.text.format.DateUtils.WEEK_IN_MILLIS, 0).toString() }
    Column(Modifier.fillMaxSize().background(Bg).pointerInput(Unit) { detectTapGestures {} }) {
        TopBar(stringResource(R.string.drawings), onClose)
        LazyVerticalGrid(GridCells.Adaptive(150.dp), Modifier.fillMaxSize().padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(16.dp),
            contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = 24.dp)) {
            item {
                Column(Modifier.clickable { board("new"); onOther(); onClose() }, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Box(Modifier.fillMaxWidth().aspectRatio(16f / 10).clip(RoundedCornerShape(14.dp)).background(Surface).border(1.dp, Line, RoundedCornerShape(14.dp)), contentAlignment = Alignment.Center) { Glyph(Icons.PLUS, Fg, 28.dp) }
                    Text(stringResource(R.string.new_drawing), color = Fg, fontSize = 14.sp, fontWeight = FontWeight.Medium)
                }
            }
            items(all.orEmpty(), key = { it.id }) { d ->
                Column(Modifier.clickable { board("open ${d.id}"); onOther(); onClose() }, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    val small = remember(d) { BitmapFactory.decodeByteArray(d.thumb, 0, d.thumb.size)?.asImageBitmap() }
                    Box(Modifier.fillMaxWidth().aspectRatio(16f / 10).clip(RoundedCornerShape(14.dp)).background(Raised).border(1.dp, Line, RoundedCornerShape(14.dp))) {
                        small?.let { Image(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Fit) }
                    }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(title(d), color = Fg, fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 2)
                            if (d.pages > 1) Text(pluralStringResource(R.plurals.pages, d.pages, d.pages), color = Muted, fontSize = 12.sp)
                        }
                        Box {
                            IconButton(Icons.MORE, stringResource(R.string.more), { menu = d.id })
                            DropdownMenu(menu == d.id, { menu = null }, containerColor = Raised) {
                                DropdownMenuItem({ Text(stringResource(R.string.rename), color = Fg) }, { menu = null; naming = d })
                                DropdownMenuItem({ Text(stringResource(R.string.delete), color = Fg) }, { menu = null; deleting = d })
                            }
                        }
                    }
                }
            }
        }
    }
    naming?.let { d -> Ask(stringResource(R.string.name), d.name, stringResource(R.string.save), onDismiss = { naming = null }) { naming = null; board("rename ${d.id} ${it.trim()}"); board("list") } }
    deleting?.let { d -> Sure(title(d), onDismiss = { deleting = null }) { deleting = null; board("delete ${d.id}") } }
}

/** Asks for a text. */
@Composable
private fun Ask(label: String, start: String, ok: String, lines: Boolean = false, onDismiss: () -> Unit, onDone: (String) -> Unit) {
    var text by remember { mutableStateOf(start) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = Raised,
        text = {
            Box(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Surface).border(1.dp, Line, RoundedCornerShape(14.dp)).padding(16.dp)) {
                if (text.isEmpty()) Text(label, color = Muted, fontSize = 16.sp)
                BasicTextField(text, { text = it }, textStyle = TextStyle(color = Fg, fontSize = 16.sp), cursorBrush = SolidColor(Accent), singleLine = !lines,
                    modifier = Modifier.fillMaxWidth().focusRequester(focus).describe(label))
            }
        },
        confirmButton = { TextButton({ onDone(text) }) { Text(ok, color = Accent) } },
        dismissButton = { TextButton(onDismiss) { Text(stringResource(R.string.cancel), color = Fg) } },
    )
}

/** Asks before something is gone for good. */
@Composable
private fun Sure(what: String, onDismiss: () -> Unit, onDelete: () -> Unit) = AlertDialog(
    onDismissRequest = onDismiss,
    containerColor = Raised,
    title = { Text(what, color = Fg, fontSize = 18.sp) },
    confirmButton = { TextButton(onDelete) { Text(stringResource(R.string.delete), color = Fg) } },
    dismissButton = { TextButton(onDismiss) { Text(stringResource(R.string.cancel), color = Fg) } },
)

@Composable
private fun Chip(text: String, modifier: Modifier, onClick: (() -> Unit)? = null) = Text(
    text, color = Muted, fontSize = 12.sp,
    modifier = modifier.clip(RoundedCornerShape(16.dp)).background(Raised).border(1.dp, Line, RoundedCornerShape(16.dp))
        .let { if (onClick != null) it.clickable(onClick = onClick) else it }.padding(horizontal = 14.dp, vertical = 8.dp),
)
