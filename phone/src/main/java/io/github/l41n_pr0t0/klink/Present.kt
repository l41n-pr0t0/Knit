package io.github.l41n_pr0t0.klink

import android.content.Context
import android.graphics.BitmapFactory
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.SystemClock
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONTokener

/** Where the computer's slides are; [count] is 0 while it knows of none. [pages]: a document, without a show. */
data class SlidePlace(val slide: Int, val count: Int, val next: Int, val pages: Boolean, val title: String, val notes: String)

/** The slides on the computer (ADR-081), while the presentation screen is open. */
object Slides {
    /** `null` until the computer answers; an older one never does. */
    val place = MutableStateFlow<SlidePlace?>(null)
    /** Pictures of the slides that came so far, by number. */
    val pictures = MutableStateFlow<Map<Int, ImageBitmap>>(emptyMap())

    /** What the computer offers to choose from; `null` until asked. */
    val files = MutableStateFlow<List<String>?>(null)

    fun reset() { place.value = null; pictures.value = emptyMap(); files.value = null }

    fun onLine(line: String) {
        if (line.startsWith("slide-files ")) {
            val names = runCatching { JSONArray(line.split(' ', limit = 3)[2]) }.getOrNull() ?: return
            files.value = List(names.length()) { names.optString(it) }
            return
        }
        parseSlides(line)?.let {
            if (it.count != place.value?.count) pictures.value = emptyMap()
            // Answers to earlier taps come while the newer ones are already shown.
            if (SystemClock.elapsedRealtime() < settle && it.slide != place.value?.slide) late = it
            else { late = null; place.value = it }
        }
        if (line.startsWith("slide-picture ")) {
            val p = line.split(' ', limit = 4)
            val n = p.getOrNull(2)?.toIntOrNull() ?: return
            val path = runCatching { JSONTokener(p[3]).nextValue() as String }.getOrNull() ?: return
            BitmapFactory.decodeFile(path)?.let { it.prepareToDraw(); pictures.value += n to it.asImageBitmap() }
            // Someone's slides: kept in memory only, until the screen closes.
            java.io.File(path).delete()
        }
    }

    private val main = android.os.Handler(android.os.Looper.getMainLooper())
    private var settle = 0L
    private var late: SlidePlace? = null

    /** Shows [slide] at once; what the computer says counts again a moment later. */
    private fun expect(slide: Int) {
        val at = place.value?.takeIf { it.count > 0 } ?: return
        val to = slide.coerceIn(1, at.count)
        place.value = at.copy(slide = to, next = if (to < at.count) to + 1 else 0)
        settle = SystemClock.elapsedRealtime() + SETTLE
        main.removeCallbacksAndMessages(null)
        main.postDelayed({ late?.let { place.value = it }; late = null }, SETTLE + 20)
    }

    /** One forward (1) or back (-1): a key, so that a slide's animations play; a document goes by whole pages. */
    fun step(id: String, by: Int) {
        val at = place.value?.takeIf { it.pages }
        when {
            at != null -> go(id, (at.slide + by).coerceIn(1, at.count))
            Opt.int(id, "slide_keys", 0) == 1 -> Link.send("key $id ${if (by > 0) "right" else "left"}")
            else -> Link.send("present $id ${if (by > 0) "next" else "previous"}")
        }
        if (at == null && place.value != null) {
            Link.send("slides $id step $by")
            place.value?.let { expect(it.slide + by) }
        }
    }

    fun go(id: String, slide: Int) { Link.send("slides $id go $slide"); expect(slide) }
}

/** How long a program may take to change its slide and the computer to see it. */
private const val SETTLE = 1200L

/** Slides whose pictures are fetched ahead; those of longer shows come when they are near. */
private const val AHEAD = 40

fun parseSlides(line: String): SlidePlace? {
    val p = line.split(' ', limit = 7)
    if (p[0] != "slides" || p.size < 7) return null
    val n = p.subList(2, 5).mapNotNull { it.toIntOrNull() }.takeIf { it.size == 3 } ?: return null
    val text = runCatching { JSONArray(p[6]) }.getOrNull() ?: return null
    return SlidePlace(n[0], n[1], n[2], p[5] == "pages", text.optString(0), text.optString(1))
}

/** How holding the button points: the word for the core, and its name. */
private val MARKS = listOf("" to R.string.laser, "spot" to R.string.spotlight, "lens" to R.string.magnifier)
private val MARK_ICONS = listOf(Icons.POINTER, "M3 5h18v14H3zM12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7z", "M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM20 20l-4.9-4.9M10.5 8v5M8 10.5h5")

@Composable
internal fun PresentScreen(id: String, onBack: () -> Unit) {
    val context = LocalContext.current
    val laser = remember { Laser(context, id) }
    DisposableEffect(Unit) {
        Slides.reset()
        Link.send("slides $id watch")
        onDispose { laser.stop(); Link.send("slides $id unwatch"); Slides.reset() }
    }
    LaunchedEffect(Unit) { Link.events.collect { if (it.startsWith("connected $id ")) Link.send("slides $id watch") } }
    val place by Slides.place.collectAsState()
    val pictures by Slides.pictures.collectAsState()
    val open = place?.takeIf { it.count > 0 }
    // The slide under the finger while it drags along the strip.
    var dragged by remember { mutableStateOf<Int?>(null) }
    val ahead = dragged ?: open?.next ?: 0
    LaunchedEffect(ahead, open?.count) {
        if (ahead > 0 && ahead !in pictures) { if (dragged != null) delay(120); Link.send("slides $id picture $ahead") }
    }
    // All the others, the nearest first, one at a time.
    val missing = open?.let { o -> (1..o.count).filter { it !in pictures && abs(it - o.slide) <= AHEAD }.minByOrNull { abs(it - o.next) } } ?: 0
    LaunchedEffect(missing, pictures.size, open?.count) { if (missing > 0) { delay(60); Link.send("slides $id picture $missing"); delay(3000); Link.send("slides $id picture $missing") } }
    // The talk starts when the user says so, not when the screen opens.
    var running by rememberSaveable { mutableStateOf(false) }
    var seconds by rememberSaveable { mutableLongStateOf(0L) }
    LaunchedEffect(running) { while (running) { delay(1000); seconds++ } }
    var mark by remember { mutableIntStateOf(Opt.int(id, "point_mark", 0).coerceIn(0, 2)) }
    var zoom by remember { mutableIntStateOf(Opt.int(id, "lens_zoom", 2).coerceIn(2, 5)) }

    val files by Slides.files.collectAsState()
    var choosing by remember { mutableStateOf(false) }
    val choose = { Slides.files.value = null; Link.send("slides $id files"); choosing = true }

    @Composable
    fun Timer() = Row(Modifier.padding(start = 8.dp, top = 4.dp, bottom = if (open == null) 16.dp else 0.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(String.format(Locale.ROOT, "%02d:%02d", seconds / 60, seconds % 60), color = Fg, fontFamily = FontFamily.Monospace,
            fontSize = 40.sp, fontWeight = FontWeight.Medium, letterSpacing = (-1).sp)
        Spacer(Modifier.size(12.dp))
        Text(if (running) stringResource(R.string.pause) else if (seconds == 0L) stringResource(R.string.start) else stringResource(R.string.resume), color = Muted, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { running = !running }.padding(8.dp))
        Text(stringResource(R.string.reset), color = Accent, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { seconds = 0; running = false }.padding(8.dp))
        open?.let {
            Spacer(Modifier.weight(1f))
            Text("${dragged ?: it.slide} / ${it.count}", color = if (dragged == null) Fg else Accent, fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold, maxLines = 1, modifier = Modifier.padding(end = 8.dp))
        }
    }

    /** Drag to a slide, let go to show it. */
    @Composable
    fun Strip() {
        if (place != null && open == null) {
            Box(Modifier.fillMaxWidth().padding(bottom = 12.dp)) {
                Row(
                    Modifier.fillMaxWidth().height(48.dp).clip(RoundedCornerShape(16.dp)).background(Surface).clickable { choose() }.padding(horizontal = 16.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
                ) { Glyph(Icons.FILE, Muted, 20.dp); Text(stringResource(R.string.choose_slides), color = Fg, fontSize = 15.sp, fontWeight = FontWeight.SemiBold) }
            }
        }
        val at = open?.takeIf { it.count > 1 } ?: return
        SlideStrip(at.slide, at.count, { dragged = it }, { Slides.go(id, it); dragged = null })
    }

    /** All of it is the Next button. With slides it shows the one to come, and this one's notes. */
    @Composable
    fun Next(modifier: Modifier) {
        val picture = pictures[ahead]
        val notes = open?.notes.orEmpty()
        val bare = picture == null && notes.isEmpty()
        Box(
            modifier.clip(RoundedCornerShape(28.dp)).background(if (bare) Fg else Surface).describe(stringResource(R.string.next_slide))
                .clickable { Slides.step(id, 1) },
            contentAlignment = Alignment.Center,
        ) {
            if (bare) { Glyph(Icons.NEXT, Bg, 56.dp); return@Box }
            Column(Modifier.fillMaxSize().padding(12.dp), verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically), horizontalAlignment = Alignment.CenterHorizontally) {
                picture?.let {
                    Image(it, null, Modifier.weight(1f, fill = false).aspectRatio(it.width.toFloat() / it.height).clip(RoundedCornerShape(16.dp)), contentScale = ContentScale.Fit)
                }
                if (notes.isNotEmpty()) Text(notes, color = Fg, fontSize = 17.sp, lineHeight = 25.sp,
                    modifier = Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(start = 6.dp, end = 6.dp, bottom = 56.dp))
            }
            Box(Modifier.align(Alignment.BottomEnd).padding(14.dp).size(52.dp).clip(CircleShape).background(Fg), contentAlignment = Alignment.Center) { Glyph(Icons.NEXT, Bg, 26.dp) }
        }
    }

    /** The laser, the spotlight or the magnifier; tapping the magnifier again makes it stronger. */
    @Composable
    fun Marks() = Row(Modifier.fillMaxWidth().padding(6.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        MARKS.forEachIndexed { i, (_, name) ->
            val on = i == mark
            val label = stringResource(name)
            Box(
                Modifier.weight(1f).height(44.dp).clip(RoundedCornerShape(16.dp)).background(if (on) Accent.copy(alpha = 0.2f) else Surface.copy(alpha = 0f))
                    .clickable {
                        if (on && i == 2) { zoom = if (zoom == 5) 2 else zoom + 1; Opt.put(id, "lens_zoom", zoom) }
                        mark = i; Opt.put(id, "point_mark", i)
                    }.semantics { contentDescription = label; selected = on },
                contentAlignment = Alignment.Center,
            ) {
                if (on && i == 2) Text("$zoom×", color = Accent, fontSize = 16.sp, fontWeight = FontWeight.Bold)
                else Glyph(MARK_ICONS[i], if (on) Accent else Muted, 22.dp)
            }
        }
    }

    @Composable
    fun Small(modifier: Modifier) = Row(modifier, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(
            Modifier.weight(1f).fillMaxHeight().clip(RoundedCornerShape(24.dp)).background(Surface).border(1.dp, Line, RoundedCornerShape(24.dp))
                .describe(stringResource(R.string.previous_slide)).clickable { Slides.step(id, -1) },
            contentAlignment = Alignment.Center,
        ) { Glyph(Icons.PREVIOUS, Fg, 32.dp) }
        Column(
            Modifier.weight(1f).fillMaxHeight().clip(RoundedCornerShape(24.dp)).background(Accent.copy(alpha = 0.08f))
                .border(1.5.dp, Accent, RoundedCornerShape(24.dp)),
        ) {
            Column(
                Modifier.weight(1f).fillMaxWidth().describe(stringResource(R.string.hold_to_point))
                    // finally: a cancelled gesture (finger slid off, screen left) still stops the laser.
                    .pointerInput(mark, zoom) {
                        val how = MARKS[mark].first + if (mark == 2) " $zoom" else ""
                        awaitEachGesture { awaitFirstDown(); laser.start(how); try { waitForUp() } finally { laser.stop() } }
                    },
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterVertically),
            ) {
                Glyph(MARK_ICONS[mark], Accent, 26.dp)
                Text(stringResource(R.string.tilt_to_aim), color = Muted, fontSize = 12.sp)
            }
            // An older computer has the laser only.
            if (place != null) Marks()
        }
    }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = maxWidth > maxHeight
        Column(Modifier.fillMaxSize().padding(start = 16.dp, end = 16.dp, bottom = 20.dp)) {
            TopBar(stringResource(R.string.presentation), onBack) {
                Box {
                    if (open != null) IconButton(Icons.FILE, stringResource(R.string.choose_slides), { choose() })
                    DropdownMenu(choosing && files != null, { choosing = false }, containerColor = Raised) {
                        files.orEmpty().forEachIndexed { i, name ->
                            DropdownMenuItem({ Text(name, color = Fg, maxLines = 1, overflow = TextOverflow.MiddleEllipsis) }, { choosing = false; Link.send("slides $id open $i") })
                        }
                        if (files?.isEmpty() == true) DropdownMenuItem({ Text(stringResource(R.string.no_slides), color = Muted) }, { choosing = false })
                    }
                }
                IconButton(Icons.FULLSCREEN, stringResource(R.string.full_screen_on_computer), { Link.send(if (place == null) "present $id start" else "slides $id start") })
                IconButton(Icons.STOP, stringResource(R.string.end_slideshow), { Link.send("present $id stop") })
            }
            if (wide) Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Column(Modifier.weight(1f)) { Timer(); Strip(); Small(Modifier.weight(1f)) }
                Next(Modifier.weight(1f).fillMaxHeight())
            } else {
                Timer()
                Strip()
                Next(Modifier.weight(1f).fillMaxWidth())
                Small(Modifier.padding(top = 10.dp).height(if (place == null) 120.dp else 152.dp))
            }
        }
    }
}

/** Follows the finger smoothly; only crossing to another slide concerns the rest of the screen. */
@Composable
private fun SlideStrip(slide: Int, count: Int, onDrag: (Int) -> Unit, onGo: (Int) -> Unit) {
    var finger by remember { mutableStateOf<Float?>(null) }
    Slider(
        finger ?: slide.toFloat(),
        { if (finger?.roundToInt() != it.roundToInt()) onDrag(it.roundToInt()); finger = it },
        Modifier.padding(start = 8.dp, end = 8.dp, bottom = 12.dp).height(40.dp).describe(stringResource(R.string.go_to_slide)),
        valueRange = 1f..count.toFloat(),
        onValueChangeFinished = { finger?.let { onGo(it.roundToInt()) }; finger = null },
        colors = SliderDefaults.colors(thumbColor = Accent, activeTrackColor = Accent, inactiveTrackColor = Line),
    )
}

/** While held, the phone's turning moves a pointer on the computer's screen. */
private class Laser(context: Context, private val id: String) : SensorEventListener {
    private val sensors = context.getSystemService(SensorManager::class.java)
    private var last = 0L
    private var on = false
    private var how = ""
    private var sent = 0L

    fun start(how: String) {
        val gyro = sensors.getDefaultSensor(Sensor.TYPE_GYROSCOPE) ?: return
        on = true; last = 0L; sent = 0L; this.how = how
        sensors.registerListener(this, gyro, SensorManager.SENSOR_DELAY_GAME)
    }

    fun stop() {
        if (!on) return
        on = false
        sensors.unregisterListener(this)
        Link.send("pointer-stop $id")
    }

    override fun onSensorChanged(e: SensorEvent) {
        // A reading delivered after stop() would show the pointer again on the computer.
        if (!on) return
        if (last != 0L) {
            val dt = (e.timestamp - last) / 1e9f
            // Turning left/right (z) and tilting up/down (x), as fractions of the screen; 0.6 rad crosses it.
            val dx = -e.values[2] * dt / 0.6f * Opt.laserFactor(id)
            val dy = -e.values[0] * dt / 0.6f * Opt.laserFactor(id)
            // The computer hides a pointer it hears nothing of for half a second: a still hand keeps it.
            val now = SystemClock.elapsedRealtime()
            if (abs(dx) + abs(dy) > 0.0005f || now - sent > 200) {
                sent = now
                Link.send("pointer $id ${num(dx)} ${num(dy)} $how".trim())
            }
        }
        last = e.timestamp
    }

    override fun onAccuracyChanged(s: Sensor?, a: Int) {}
}
