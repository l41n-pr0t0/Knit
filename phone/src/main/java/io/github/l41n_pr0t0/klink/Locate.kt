package io.github.l41n_pr0t0.klink

import android.Manifest
import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.core.location.LocationListenerCompat
import androidx.core.location.LocationManagerCompat
import androidx.core.location.LocationRequestCompat
import org.json.JSONObject

/**
 * Tells a computer where this phone is (ADR-083), if "Share location" is on for it under Find my
 * phone. Each time, a notification here says who looked. Android's own location, no Google service.
 */
object Locate {
    const val KEY = "find_location"
    /** Good enough to stop looking, in metres. */
    private const val GOOD = 30f
    private const val LOOK_MS = 25_000L

    /** What Android must allow: also with Knit in the background, which is where it always is then. */
    val permissions = listOfNotNull(
        Manifest.permission.ACCESS_FINE_LOCATION,
        if (Build.VERSION.SDK_INT >= 29) Manifest.permission.ACCESS_BACKGROUND_LOCATION else null,
    )

    fun allowed(context: Context) = permissions.all { context.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }

    fun onLine(context: Context, line: String) {
        if (!line.startsWith("locate ")) return
        val device = Send.paired.find { it.id == line.substringAfter(' ') } ?: return
        fun error(why: String) = Link.send("location ${device.id} ${JSONObject().put("error", why)}")
        if (!Opt.bool(device.id, KEY, false)) return error("off")
        if (!allowed(context)) return error("permission")
        context.getSystemService(NotificationManager::class.java).notify("locate ${device.id}".hashCode(),
            Notification.Builder(context, KlinkService.CHANNEL_PING)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(context.localized().getString(R.string.located_by, device.name))
                .setShowWhen(true)
                .build())
        look(context) { at -> if (at == null) error("none") else Link.send("location ${device.id} ${JSONObject().put("place", place(at))}") }
    }

    private fun place(l: Location) = JSONObject().put("lat", l.latitude).put("lon", l.longitude)
        .put("accuracy", l.accuracy.toDouble()).put("at", l.time)

    /** The best of all providers within [LOOK_MS], else the last place Android knows. */
    @SuppressLint("MissingPermission") // asked just before
    private fun look(context: Context, done: (Location?) -> Unit) {
        val manager = context.getSystemService(LocationManager::class.java)
        val main = Handler(Looper.getMainLooper())
        main.post {
            var best: Location? = null
            var over = false
            lateinit var listener: LocationListenerCompat
            fun end() {
                if (over) return
                over = true
                main.removeCallbacksAndMessages(null)
                manager.removeUpdates(listener)
                done(best ?: manager.allProviders.mapNotNull { runCatching { manager.getLastKnownLocation(it) }.getOrNull() }.maxByOrNull { it.time })
            }
            listener = LocationListenerCompat { l ->
                if (better(l.accuracy, best?.accuracy)) best = l
                if (l.hasAccuracy() && l.accuracy <= GOOD) end()
            }
            val request = LocationRequestCompat.Builder(1000).setQuality(LocationRequestCompat.QUALITY_HIGH_ACCURACY).build()
            val on = if (LocationManagerCompat.isLocationEnabled(manager)) manager.getProviders(true) - LocationManager.PASSIVE_PROVIDER else emptyList()
            for (p in on) runCatching { LocationManagerCompat.requestLocationUpdates(manager, p, request, listener, Looper.getMainLooper()) }
            if (on.isEmpty()) end() else main.postDelayed(::end, LOOK_MS)
        }
    }

    fun better(new: Float, old: Float?) = old == null || new <= old
}
