package io.github.l41n_pr0t0.klink

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.FileProvider
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** "Take a photo" in the Knit window (ADR-077): the camera opens here, and the photo goes to that computer. */
object Insert {
    private const val NOTIFY = 5

    fun onLine(context: Context, line: String) {
        if (!line.startsWith("insert-requested ")) return
        val device = Send.paired.find { it.id == line.substringAfter(' ') } ?: return
        val open = PendingIntent.getActivity(context, device.id.hashCode(), Intent(context, InsertActivity::class.java)
            .putExtra("device", device.id).putExtra("name", device.name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        // Android opens it by itself only while the phone is locked or Knit is in front; else a tap does.
        context.getSystemService(NotificationManager::class.java).notify(NOTIFY,
            Notification.Builder(context, KlinkService.CHANNEL_PING)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(context.localized().getString(R.string.insert_photo, device.name))
                .setContentIntent(open)
                .setFullScreenIntent(open, true)
                .setAutoCancel(true)
                .setTimeoutAfter(120_000)
                .build())
    }

    fun done(context: Context) = context.getSystemService(NotificationManager::class.java).cancel(NOTIFY)
}

/** Only passes on to the camera app, and sends what comes back. */
class InsertActivity : ComponentActivity() {
    private var photo: File? = null

    private val camera = registerForActivityResult(ActivityResultContracts.TakePicture()) { taken ->
        val file = photo
        if (taken && file != null && file.length() > 0) send(file) else { file?.delete(); finish() }
    }
    // The camera app needs no permission, but Android asks for it of an app that lists it, as Knit does.
    private val permission = registerForActivityResult(ActivityResultContracts.RequestPermission()) { if (it) shoot() else finish() }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Insert.done(this)
        photo = savedInstanceState?.getString("photo")?.let(::File)
        if (savedInstanceState != null) return // the camera is open, and answers this new instance
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) shoot()
        else permission.launch(Manifest.permission.CAMERA)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString("photo", photo?.path)
    }

    private fun uri(file: File): Uri = FileProvider.getUriForFile(this, "$packageName.files", file)

    private fun shoot() {
        val name = SimpleDateFormat("yyyy-MM-dd HH.mm.ss", Locale.US).format(Date())
        val file = File(cacheDir, "outgoing/${System.currentTimeMillis()}/Photo $name.jpg")
        file.parentFile?.mkdirs()
        photo = file
        try { camera.launch(uri(file)) } catch (_: ActivityNotFoundException) { finish() }
    }

    /** The photo itself as a file, and a picture on the computer's clipboard to paste. */
    private fun send(file: File) {
        val device = intent.getStringExtra("device") ?: return finish()
        Toast.makeText(this, localized().getString(R.string.sending_to, intent.getStringExtra("name")), Toast.LENGTH_SHORT).show()
        val (app, uri) = applicationContext to uri(file)
        Thread {
            Link.send("share $device ${file.path}")
            Clips.png(app, uri)?.let { Link.send("clip-send $device ${it.path}") }
        }.start()
        finish()
    }
}
