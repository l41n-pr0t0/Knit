package io.github.l41n_pr0t0.klink

import android.annotation.SuppressLint
import android.app.Notification
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.system.Os
import androidx.core.app.ServiceCompat
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import java.io.File
import java.io.FileOutputStream
import java.io.IOException

/**
 * This phone's microphone as an input device of the computer (ADR-082): 48 kHz mono s16le into a
 * named pipe the core sends as one endless payload (`mic-send`). On until turned off here, in the
 * notification, or until the computer is gone.
 */
class MicService : Service() {
    /** The recording now: an older one that ends late must not stop a newer. */
    @Volatile private var current: Any? = null

    override fun onBind(intent: Intent?) = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val device = intent?.getStringExtra("device")
        if (device == null) { stop(); return START_NOT_STICKY }
        val words = localized()
        val off = PendingIntent.getService(this, 0, Intent(this, MicService::class.java), PendingIntent.FLAG_IMMUTABLE)
        val n = Notification.Builder(this, KlinkService.CHANNEL_RUNNING)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(words.getString(R.string.microphone))
            .setContentText(intent.getStringExtra("name"))
            .addAction(Notification.Action.Builder(Icon.createWithResource(this, R.drawable.ic_notification), words.getString(R.string.stop), off).build())
            .build()
        try {
            ServiceCompat.startForeground(this, NOTIFY, n, if (Build.VERSION.SDK_INT >= 30) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0)
        } catch (_: SecurityException) { stop(); return START_NOT_STICKY } // the permission was taken back
        record(device)
        return START_NOT_STICKY
    }

    @SuppressLint("MissingPermission") // asked for by the button; without it the recorder does not start
    private fun record(device: String) {
        val chunk = RATE / 100 * 2 // 10 ms
        val recorder = runCatching {
            AudioRecord(
                MediaRecorder.AudioSource.MIC, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT,
                maxOf(chunk * 4, AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)),
            )
        }.getOrNull()
        if (recorder?.state != AudioRecord.STATE_INITIALIZED) { recorder?.release(); stop(); return }
        val pipe = File(cacheDir, "mic.pcm").apply { delete() }
        runCatching { Os.mkfifo(pipe.path, "600".toInt(8)) }.onFailure { recorder.release(); stop(); return }
        val me = Any()
        current = me
        state.value = device
        // The core opens the pipe to read once asked; opening it to write waits for that.
        Link.send("mic-send $device ${pipe.path}")
        Thread({
            try {
                FileOutputStream(pipe).use { out ->
                    recorder.startRecording()
                    val buf = ByteArray(chunk)
                    while (current === me) {
                        val n = recorder.read(buf, 0, buf.size)
                        if (n < 0) break
                        out.write(buf, 0, n)
                    }
                }
            } catch (_: IOException) {
                // The computer went, or could not make the input.
            } catch (_: IllegalStateException) {
                // Another app has the microphone.
            } finally {
                recorder.release()
                Handler(Looper.getMainLooper()).post { if (current === me) stop() }
            }
        }, "Mic").start()
    }

    private fun stop() {
        current = null
        state.value = null
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() { current = null; state.value = null; super.onDestroy() }

    companion object {
        private const val NOTIFY = 8
        private const val RATE = 48000
        private val state = MutableStateFlow<String?>(null)
        /** The computer this phone is a microphone of now, if any. */
        val on: StateFlow<String?> = state

        fun start(context: Context, device: String, name: String) =
            context.startForegroundService(Intent(context, MicService::class.java).putExtra("device", device).putExtra("name", name))

        fun stop(context: Context) { context.stopService(Intent(context, MicService::class.java)) }
    }
}
