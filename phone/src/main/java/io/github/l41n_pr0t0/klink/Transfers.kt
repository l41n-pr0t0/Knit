package io.github.l41n_pr0t0.klink

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.PowerManager
import android.provider.DocumentsContract
import android.text.format.Formatter
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.flow.MutableStateFlow

/** Files on their way to ([out]) or from a computer, as the core's `transfer` line tells. */
data class Transfer(
    val id: String,
    val out: Boolean,
    val done: Int,
    val all: Int,
    val percent: Int,
    val speed: Long,
    val file: String,
    val device: String,
) {
    /** "2/20 · 45% · 12 MB/s": numbers only, the same in every language. */
    fun detail(size: (Long) -> String) = listOfNotNull(
        "${(done + 1).coerceAtMost(all)}/$all".takeIf { all > 1 },
        "$percent%",
        "${size(speed)}/s".takeIf { speed > 0 },
    ).joinToString(" · ")
}

/**
 * One notification for each transfer (ADR-079): progress with Cancel, which then becomes what was
 * sent, or what arrived with Open and Share. The app's screens show the same through [running].
 */
class Transfers(private val context: Context) {
    private val nm = context.getSystemService(NotificationManager::class.java)
    private val words get() = context.localized()
    /** What arrived of each computer's batch. */
    private val arrived = mutableMapOf<String, MutableList<Arrived>>()
    /** Keeps the processor on while files move with the screen off. */
    private val awake = context.getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "knit:transfer").apply { setReferenceCounted(false) }

    class Arrived(val name: String, val uri: Uri?, val mime: String, val note: String?)

    init {
        nm.createNotificationChannel(NotificationChannel(CHANNEL, words.getString(R.string.channel_transfers), NotificationManager.IMPORTANCE_LOW))
        running.value = emptyList()
    }

    fun stop() {
        running.value.forEach { nm.cancel(tag(it.id, it.out), NOTIFY) }
        running.value = emptyList()
        awake.release()
    }

    fun arrived(device: String, file: Arrived) { arrived.getOrPut(device) { mutableListOf() } += file }

    fun on(t: Transfer) {
        running.value = running.value.filterNot { it.id == t.id && it.out == t.out } + t
        awake.acquire(60_000)
        show(t.id, t.out, Notification.Builder(context, CHANNEL)
            .setContentTitle(words.getString(if (t.out) R.string.sending_to else R.string.receiving_from, t.device))
            .setContentText(t.detail { Formatter.formatShortFileSize(words, it) })
            .setProgress(100, t.percent, t.percent == 0)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .addAction(cancel(t.id, t.out)))
    }

    fun end(e: Event.TransferEnd) {
        running.value = running.value.filterNot { it.id == e.id && it.out == e.out }
        if (running.value.isEmpty()) awake.release()
        val got = if (e.out) null else arrived.remove(e.id)
        when {
            // What arrived before it stopped is there all the same.
            !got.isNullOrEmpty() -> received(e.id, got)
            e.how == "done" && e.out -> show(e.id, true, Notification.Builder(context, CHANNEL)
                .setContentTitle(words.getString(R.string.file_sent, what(e.files, e.last)))
                .setContentText(e.device)
                .setAutoCancel(true)
                .setTimeoutAfter(60_000))
            e.how == "waiting" -> show(e.id, e.out, Notification.Builder(context, CHANNEL)
                .setContentTitle(words.getString(R.string.waiting_for, e.device))
                .setContentText(what(e.files, e.last).takeIf { e.out })
                .setAutoCancel(true)
                .also { if (e.out) it.addAction(cancel(e.id, true)) })
            // A failure has a notification of its own, with the reason.
            else -> nm.cancel(tag(e.id, e.out), NOTIFY)
        }
    }

    private fun received(device: String, got: List<Arrived>) {
        nm.cancel(tag(device, false), NOTIFY)
        val uris = ArrayList(got.mapNotNull { it.uri })
        val id = (++count) * 4 + NOTIFY
        val one = got.singleOrNull()
        val b = Notification.Builder(context, if (Opt.bool(device, "share_sound", true)) Everyday.CHANNEL_RECEIVED else Everyday.CHANNEL_QUIET)
            .setContentTitle(words.getString(R.string.file_received, what(got.size, got.last().name)))
            .setContentText(got.firstNotNullOfOrNull { it.note } ?: Send.paired.find { it.id == device }?.name)
            .setAutoCancel(true)
        if (uris.isNotEmpty()) {
            val open = PendingIntent.getActivity(context, id, if (one != null) view(one) else folder(), PendingIntent.FLAG_IMMUTABLE)
            b.setContentIntent(open)
            b.addAction(action(R.string.open, open))
            // shortcut: Share takes the first 500 files, as an intent holds about 1 MB; more needs a file list provider.
            val share = Intent(Intent.ACTION_SEND_MULTIPLE).setType(if (got.all { it.mime.startsWith("image/") }) "image/*" else one?.mime ?: "*/*")
                .putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(uris.take(500)))
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            val chooser = Intent.createChooser(share, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            b.addAction(action(R.string.share, PendingIntent.getActivity(context, id + 1, chooser, PendingIntent.FLAG_IMMUTABLE)))
        }
        nm.notify(id, b.setSmallIcon(R.drawable.ic_notification).build())
    }

    private fun view(file: Arrived) = Intent(Intent.ACTION_VIEW).setDataAndType(file.uri, file.mime)
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)

    /** Where several files are: the chosen folder, else the system's Downloads. */
    private fun folder(): Intent {
        val chosen = Received.folder() ?: return Intent(android.app.DownloadManager.ACTION_VIEW_DOWNLOADS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val dir = DocumentsContract.buildDocumentUriUsingTree(chosen, DocumentsContract.getTreeDocumentId(chosen))
        return Intent(Intent.ACTION_VIEW).setDataAndType(dir, DocumentsContract.Document.MIME_TYPE_DIR)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }

    private fun what(files: Int, last: String) =
        last.substringAfterLast('/').takeIf { files == 1 && it.isNotEmpty() } ?: words.resources.getQuantityString(R.plurals.file_count, files, files)

    private fun cancel(id: String, out: Boolean): Notification.Action {
        val i = Intent(context, CancelTransfer::class.java).setData(Uri.parse("knit:${tag(id, out)}")).putExtra("id", id).putExtra("out", out)
        return action(R.string.cancel, PendingIntent.getBroadcast(context, 0, i, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
    }

    private fun action(label: Int, then: PendingIntent) = Notification.Action.Builder(null, words.getString(label), then).build()

    private fun show(id: String, out: Boolean, b: Notification.Builder) = nm.notify(tag(id, out), NOTIFY, b.setSmallIcon(R.drawable.ic_notification).build())

    companion object {
        private const val CHANNEL = "transfers"
        private const val NOTIFY = 1000
        private var count = 0
        val running = MutableStateFlow<List<Transfer>>(emptyList())

        private fun tag(id: String, out: Boolean) = "$id/${if (out) "out" else "in"}"

        fun cancel(id: String, out: Boolean) {
            if (out) Send.canceled += id
            Link.send("share-cancel $id ${if (out) "out" else "in"}")
        }
    }
}

/** "Cancel" on a transfer's notification. */
class CancelTransfer : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) { i.getStringExtra("id")?.let { Transfers.cancel(it, i.getBooleanExtra("out", true)) } }
}

/** What is on its way, to or from [device] or every computer. */
@Composable
fun TransferCards(device: String? = null, modifier: Modifier = Modifier) {
    val all by Transfers.running.collectAsState()
    val context = LocalContext.current
    val shown = all.filter { device == null || it.id == device }
    if (shown.isEmpty()) return
    Column(modifier, verticalArrangement = Arrangement.spacedBy(10.dp)) {
        for (t in shown) {
            Column(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(Surface).border(1.dp, Accent, RoundedCornerShape(20.dp))
                    .padding(start = 16.dp, top = 4.dp, end = 6.dp, bottom = 14.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(if (t.out) R.string.sending_to else R.string.receiving_from, t.device), color = Fg, fontSize = 15.sp,
                        fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    IconButton(Icons.CLOSE, stringResource(R.string.cancel), { Transfers.cancel(t.id, t.out) })
                }
                Bar(t.percent / 100f, Modifier.fillMaxWidth().padding(end = 10.dp), 8.dp)
                Row(Modifier.padding(top = 8.dp, end = 10.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(t.detail { Formatter.formatShortFileSize(context, it) }, color = Muted, fontSize = 12.sp)
                    Text(t.file, color = Muted, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}
