package io.github.cfraz89.slipstream

import android.content.Context
import android.os.SystemClock
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean

/** Read-only, opt-in and off the Android Auto reader thread. */
object AudioRoutingDiagnostics {
    const val ENABLED = "bmw_audio_routing_diagnostics"
    private val busy = AtomicBoolean(false)
    @Volatile private var last = -10_000L

    @Synchronized
    fun request(context: Context) {
        try {
            val app = context.applicationContext
            if (!Profiles.prefs(app).getBoolean(ENABLED, false)) return
            val now = SystemClock.elapsedRealtime()
            if (now - last < 10_000L || !busy.compareAndSet(false, true)) return
            last = now
            try {
                Thread({
                    try {
                        if (Profiles.prefs(app).getBoolean(ENABLED, false)) {
                            val summary = ShizukuDisplay.audioDiagnostics()
                            if (Profiles.prefs(app).getBoolean(ENABLED, false)) {
                                Log.i("slipstream", "BMW TEST 29: audio routing diagnostics " +
                                    (summary ?: "Shizuku unavailable"))
                            }
                        }
                    } catch (_: RuntimeException) {
                        Log.w("slipstream", "BMW TEST 29: audio routing diagnostics unavailable")
                    } finally {
                        busy.set(false)
                    }
                }, "slipstream-audio-observer").apply { isDaemon = true; start() }
            } catch (_: RuntimeException) {
                busy.set(false)
            }
        } catch (_: RuntimeException) {
            // Diagnostics must never propagate into the AA session.
        }
    }
}
