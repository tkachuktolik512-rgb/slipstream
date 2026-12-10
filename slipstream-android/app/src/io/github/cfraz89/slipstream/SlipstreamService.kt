package io.github.cfraz89.slipstream

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothSocket
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.SystemClock
import android.util.Log
import java.io.File
import java.io.IOException

/**
 * Waits for a head unit, pages it until it dials the iAP service, and runs one session at a
 * time. The platform build runs it from boot; the generic one from its activity.
 */
class SlipstreamService : Service() {
    companion object {
        private const val TAG = "slipstream"
        const val CHANNEL = "slipstream"
        const val NOTIFICATION_ID = 1
        /** The notification's Turn off. */
        const val ACTION_STOP = "io.github.cfraz89.slipstream.STOP"
        /** Try again after giving up on a unit. */
        const val ACTION_RETRY = "io.github.cfraz89.slipstream.RETRY"
        /**
         * End the session by hand. The unit is then left alone, as one given up on is: until it
         * links afresh, or Retry.
         */
        const val ACTION_DISCONNECT = "io.github.cfraz89.slipstream.DISCONNECT"
        const val WAITING = "Waiting for the head unit"
        const val CHECK = "CHECK CONNECTION"
        // Only a new bonded ACL link after a long streamed session may rearm automatically.
        private const val STABLE_SESSION_MS = 60_000L
        private const val BLOCKED_CHANNEL = "blocked"
        private const val BLOCKED_ID = 4

        /** How often to page an absent unit, and how long to wait before cycling a link that is up. */
        private const val OFFER_WAIT_MS = 20_000L
        private const val OFFER_WAIT_MAX_MS = 60_000L
        /** Once the head unit's link is up, how long it gets to dial iAP before we dial it. */
        private const val UNIT_DIAL_GRACE_MS = 3_000L
        /** How long a session on a channel we dialled is still setting up iAP2, and can give way. */
        private const val DIALLED_SETUP_MS = 6_000L
        private const val MAX_CYCLES = 2
        /** At most this many relinks after sessions in any window this long. */
        private const val MAX_RELINKS = 3
        private const val RELINK_WINDOW_MS = 30_000L

        fun createChannel(context: Context) {
            context.getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(CHANNEL, "Connection", NotificationManager.IMPORTANCE_LOW),
            )
        }

        private fun name(device: BluetoothDevice): String = try {
            device.name ?: device.address
        } catch (e: SecurityException) {
            device.address
        }

        private fun now() = SystemClock.elapsedRealtime()
    }

    private val thread = HandlerThread("slipstream")
    private lateinit var notification: Notification.Builder
    private lateinit var handler: Handler
    private lateinit var bluetooth: Bluetooth
    private lateinit var wifi: AccessoryWifi
    private var session: Session? = null
    /** The session ending is [disconnect]'s doing. */
    private var disconnecting = false
    /** The head unit disconnected by hand, refused until it links afresh or Retry. */
    private var disconnected: BluetoothDevice? = null
    private var sessionDialled = false
    private var sessionStarted = 0L
    /** Where we can't page, a unit already linked at start gets only the dial grace. */
    private var offerWait = if (Variant.canPage()) OFFER_WAIT_MS else UNIT_DIAL_GRACE_MS
    private var waitingSince = 0L
    /** Bluetooth cycles left before only dialling; refilled by a session. */
    private var cyclesLeft = MAX_CYCLES
    /** The head unit given up on, for Retry. */
    private var gaveUpOn: BluetoothDevice? = null
    /** When the relinks in the last [RELINK_WINDOW_MS] went, oldest first. */
    private val relinks = ArrayDeque<Long>()
    private var pendingRelink: Runnable? = null
    private var lastAudioObservation = ""
    private fun observeAudioRoute() {
        try {
            val manager = getSystemService(AudioManager::class.java) ?: return
            val attributes = AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build()
            val outputs = manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
                .map { it.type }.sorted()
            val route = if (Build.VERSION.SDK_INT >= 33) {
                manager.getAudioDevicesForAttributes(attributes).map { it.type }.sorted().toString()
            } else "unavailable"
            val detail = "musicActive=${manager.isMusicActive} expectedMediaRoute=$route availableOutputs=$outputs speakerType=${AudioDeviceInfo.TYPE_BUILTIN_SPEAKER} a2dpType=${AudioDeviceInfo.TYPE_BLUETOOTH_A2DP}"
            if (detail != lastAudioObservation) {
                lastAudioObservation = detail
                Log.i(TAG, "BMW TEST 12D: Android audio route $detail")
            }
        } catch (e: RuntimeException) {
            val detail = "route unavailable: ${e.javaClass.simpleName}"
            if (detail != lastAudioObservation) {
                lastAudioObservation = detail
                Log.w(TAG, "BMW TEST 12D: $detail")
            }
        }
    }

    private var guardLatched = false
    private var rearmOnFreshLink: BluetoothDevice? = null
    private var wifiRecoveryUnit: BluetoothDevice? = null
    private var wifiRecoveryFailures = 0
    private var wifiRetryAt = 0L
    @Volatile private var destroying = false
    private lateinit var stopAction: Notification.Action
    private lateinit var retryAction: Notification.Action

    override fun onCreate() {
        super.onCreate()
        Variant.prepare(this)
        Profiles.settle(this)
        createChannel(this)
        stopAction = action("Turn off", ACTION_STOP, 0)
        retryAction = action("Reset / Retry once", ACTION_RETRY, 1)
        notification = Notification.Builder(this, CHANNEL)
            .setContentTitle(applicationInfo.loadLabel(packageManager))
            .setContentText(WAITING)
            .setSmallIcon(Variant.NOTIFICATION_ICON)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .setContentIntent(Variant.openApp(this))
            .setActions(stopAction)
        startForeground(NOTIFICATION_ID, notification.build(), Variant.foregroundServiceTypes())
        Variant.onStatus(this, WAITING, false)

        Native.init(File(filesDir, "homekit.bin").path, Variant.REPORTER)
        thread.start()
        handler = Handler(thread.looper)
        wifi = AccessoryWifi(this, handler)
        AccessoryWifi.reset()
        bluetooth = Bluetooth(this, handler) { socket -> handler.post { accept(socket) } }
        if (!Variant.canPage()) {
            // A unit dials iAP only on a fresh link, and may carry it on a channel we dial then
            // too: give it a moment to dial first.
            bluetooth.setOnUnitLinked { unit ->
                // An early/failed session never rearms automatically. A fresh bonded link
                // after a long streamed session permits a single new native attempt.
                if (destroying || disconnected == unit) return@setOnUnitLinked
                if (session == null && wifiRecoveryUnit == unit) {
                    scheduleWifiRecovery(unit)
                    return@setOnUnitLinked
                }
                if (session == null && Native.connectionGuardUsed()) {
                    if (rearmOnFreshLink != unit || disconnected == unit ||
                        !Native.resetConnectionGuard()) {
                        latchGuard(unit)
                        return@setOnUnitLinked
                    }
                    rearmOnFreshLink = null
                    guardLatched = false
                    Log.i(TAG, "BMW TEST 28: fresh link rearmed one native attempt")
                }
                if (session != null) return@setOnUnitLinked
                // A fresh link: give it the full wait before renewing it.
                gaveUpOn = null
                disconnected = null
                waitingSince = now()
                offerWait = OFFER_WAIT_MS
                if (session == null) status("${name(unit)} connected")
                handler.postDelayed({
                    if (!destroying && session == null && disconnected != unit && wifiRecoveryUnit == null && !blocked(unit)) {
                        status("Calling ${name(unit)}")
                        bluetooth.dial(unit)
                    }
                }, UNIT_DIAL_GRACE_MS)
            }
        }
        handler.post {
            bluetooth.start()
            waitingSince = now()
            handler.post(watch)
        }
    }

    private fun action(title: String, intentAction: String, requestCode: Int): Notification.Action {
        val intent = PendingIntent.getService(
            this, requestCode, Intent(this, SlipstreamService::class.java).setAction(intentAction),
            PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Action.Builder(null, title, intent).build()
    }

    /** Where things are up to, in the notification; [retryable] offers Retry where it has given up. */
    fun status(text: String, retryable: Boolean = false) {
        Log.i(TAG, "Status: $text")
        Variant.onStatus(this, text, retryable)
        synchronized(notification) {
            notification.setContentText(text)
            if (retryable) {
                notification.setActions(retryAction, stopAction)
            } else {
                notification.setActions(stopAction)
            }
            getSystemService(NotificationManager::class.java)
                .notify(NOTIFICATION_ID, notification.build())
        }
    }

    /**
     * Whether [Variant.blocker] keeps [unit] from a session. If so, says so in a notification that
     * alerts: the connection one is silent.
     */
    private fun latchGuard(unit: BluetoothDevice?) {
        if (unit != null) gaveUpOn = unit
        pendingRelink?.let(handler::removeCallbacks)
        pendingRelink = null
        if (!guardLatched) {
            guardLatched = true
            Log.w(TAG, "BMW CHECK: session ended; auto reconnect paused")
            status("$CHECK — stopped. Retry once when parked", true)
        }
    }

    private fun blocked(unit: BluetoothDevice): Boolean {
        if (session == null && Native.connectionGuardUsed()) {
            latchGuard(unit)
            return true
        }
        val manager = getSystemService(NotificationManager::class.java)
        val blocker = Variant.blocker(this)
        if (blocker == null) {
            manager.cancel(BLOCKED_ID)
            return false
        }
        status("$blocker; can't connect to ${name(unit)}", true)
        manager.createNotificationChannel(
            NotificationChannel(BLOCKED_CHANNEL, "Can't connect", NotificationManager.IMPORTANCE_HIGH),
        )
        manager.notify(
            BLOCKED_ID,
            Notification.Builder(this, BLOCKED_CHANNEL)
                .setSmallIcon(Variant.NOTIFICATION_ICON)
                .setContentTitle("Can't connect to ${name(unit)}")
                .setContentText("$blocker. Start it, then retry.")
                .setOnlyAlertOnce(true)
                .setContentIntent(Variant.openApp(this))
                .setActions(retryAction)
                .build(),
        )
        gaveUpOn = unit
        return true
    }

    /** A fresh start with the head unit given up on: its link renewed. */
    private fun retry() {
        if (session != null || destroying) return
        cancelWifiRecovery()
        if (Native.connectionGuardUsed()) {
            if (!guardLatched) latchGuard(gaveUpOn ?: bluetooth.headUnit())
            if (!Native.resetConnectionGuard()) {
                status("$CHECK — previous session still closing", true)
                return
            }
            guardLatched = false
            Log.i(TAG, "BMW CHECK: explicit retry requested")
        }
        cyclesLeft = MAX_CYCLES
        rearmOnFreshLink = null
        val unit = gaveUpOn ?: bluetooth.headUnit()
        gaveUpOn = null
        disconnected = null
        if (session != null || unit == null) {
            status(if (session != null) "Already in a session" else WAITING)
            return
        }
        status("Trying ${name(unit)} again")
        waitingSince = now()
        pendingRelink?.let(handler::removeCallbacks)
        bluetooth.relink(unit)
    }

    /** Without a session: find the head unit, and page it until it dials in. */
    private val watch = object : Runnable {
        override fun run() {
            handler.postDelayed(this, 2000)
            if (session != null) {
                observeAudioRoute()
                session?.observeNowPlaying()
                return
            }
            lastAudioObservation = ""
            val unit = bluetooth.headUnit()
            if (wifiRecoveryUnit != null) {
                val recovering = wifiRecoveryUnit ?: return
                if (bluetooth.isLinked(recovering) && pendingRelink == null) scheduleWifiRecovery(recovering)
                return
            }
            if (Native.connectionGuardUsed()) {
                latchGuard(unit)
                return
            }
            if (!Variant.canPage()) {
                // Nothing to do until the head unit links: its link coming up is the cue. A unit given
                // up on is left alone until it relinks or the user retries.
                if (unit != null && gaveUpOn == null && disconnected == null) {
                    if (bluetooth.isLinked(unit)) renewLink(unit)
                    else if (Profiles.target(this@SlipstreamService, Profiles.selected(this@SlipstreamService).id) != null &&
                        now() - waitingSince >= offerWait) {
                        // Only the already configured bonded car; never pair or cycle Bluetooth.
                        waitingSince = now()
                        bluetooth.dial(unit)
                        offerWait = minOf(offerWait * 2, OFFER_WAIT_MAX_MS)
                    }
                }
                return
            }
            if (unit == null) {
                if (now() - waitingSince >= Bluetooth.DISCOVERY_INTERVAL_MS) {
                    bluetooth.discover()
                    waitingSince = now()
                }
                return
            }
            // Android's stack brings its own profiles up on a page, which is the head unit's cue to dial
            // iAP; the link is only cycled if that turns out not to be enough.
            if (now() - waitingSince < offerWait) return
            waitingSince = now()
            if (!Variant.isConnected(unit)) {
                bluetooth.page(unit)
            } else if (Variant.setting(this@SlipstreamService, "relink", "false").toBoolean()) {
                Log.i(TAG, "No iAP channel offered in ${offerWait}ms; cycling the link")
                bluetooth.relink(unit)
                offerWait = minOf(offerWait * 2, OFFER_WAIT_MAX_MS)
            }
        }
    }

    /**
     * Where we can't page: a linked unit that hasn't dialled iAP gets a renewed link, a couple of
     * times at most so a unit that won't do CarPlay doesn't have Bluetooth cycling all day, and
     * after that is only dialled.
     */
    private fun renewLink(unit: BluetoothDevice) {
        if (now() - waitingSince < offerWait) return
        waitingSince = now()
        if (blocked(unit)) return
        // Do not cycle the entire adapter during auto connect: it disrupts HFP and
        // other bonded devices. A direct, serialized RFCOMM dial is the fallback.
        status("Calling ${name(unit)}")
        bluetooth.dial(unit)
        offerWait = minOf(offerWait * 2, OFFER_WAIT_MAX_MS)
    }

    private fun accept(socket: BluetoothSocket) {
        val dialled = bluetooth.wasDialled(socket)
        if (destroying || (wifiRecoveryUnit != null && (socket.remoteDevice != wifiRecoveryUnit || Native.connectionGuardUsed()))) {
            Bluetooth.closeQuietly(socket)
            return
        }
        if (session == null && socket.remoteDevice == disconnected) {
            Log.i(TAG, "Disconnected by hand; refusing ${socket.remoteDevice}")
            Bluetooth.closeQuietly(socket)
            return
        }
        if (session == null && blocked(socket.remoteDevice)) {
            Bluetooth.closeQuietly(socket)
            return
        }
        session?.let { current ->
            // A unit carries iAP2 on the channel it opened over one we dialled, if it opens one.
            if (!Native.connectionGuardUsed() && sessionDialled && !dialled && now() - sessionStarted < DIALLED_SETUP_MS) {
                Log.i(TAG, "The head unit dialled in; dropping the channel we dialled")
                session = null
                current.stop()
            } else {
                Log.w(TAG, "Already in a session; refusing ${socket.remoteDevice}")
                Bluetooth.closeQuietly(socket)
                return
            }
        }
        pendingRelink?.let(handler::removeCallbacks)
        pendingRelink = null
        wifiRecoveryUnit = null
        sessionDialled = dialled
        rearmOnFreshLink = null
        sessionStarted = now()
        offerWait = OFFER_WAIT_MS
        val unit = socket.remoteDevice
        status("Connecting to ${name(unit)}")
        val started = Session(this, handler, socket, wifi, { status(it) }) { ended ->
            if (destroying || session !== ended) return@Session
            session = null
            waitingSince = now()
            if (disconnecting) {
                disconnecting = false
                disconnected = unit
                gaveUpOn = unit
                latchGuard(unit)
                return@Session
            }
            if (ended.wifiTimedOut && !ended.streamed) {
                wifiRecoveryFailures = (wifiRecoveryFailures + 1).coerceAtMost(3)
                wifiRecoveryUnit = unit
                wifiRetryAt = now() + (3000L + (wifiRecoveryFailures - 1) * 1000L).coerceAtMost(5000L)
                scheduleWifiRecovery(unit)
                return@Session
            }
            wifiRecoveryFailures = 0
            if (ended.streamed) cyclesLeft = MAX_CYCLES
            if (ended.streamed && now() - sessionStarted >= STABLE_SESSION_MS && !bluetooth.isLinked(unit)) {
                rearmOnFreshLink = unit
                Log.i(TAG, "BMW TEST 28: stable session ended; eligible for one fresh bonded link")
            }
            // No immediate CarPlay restart on failure, even when AA is recovering.
            latchGuard(unit)
        }
        session = started
        try {
            started.start(bluetooth.name(), bluetooth.address(), codec())
        } catch (e: IOException) {
            Log.e(TAG, "Could not start a session", e)
            Bluetooth.closeQuietly(socket)
            session = null
            if (Native.connectionGuardUsed()) latchGuard(unit)
            else status("Connection failed: ${e.message}", true)
        }
    }

    private fun disconnect() {
        val recovering = wifiRecoveryUnit
        cancelWifiRecovery()
        if (recovering != null) {
            disconnected = recovering
            latchGuard(recovering)
        }
        val current = session ?: return
        disconnecting = true
        current.stop()
    }

    private fun cancelWifiRecovery() {
        pendingRelink?.let(handler::removeCallbacks)
        pendingRelink = null
        wifiRecoveryUnit = null
        wifiRecoveryFailures = 0
        wifiRetryAt = 0
    }

    /** Only the explicitly classified pre-stream Wi-Fi timeout is automatically rearmed.
     * Other native failures keep the existing manual safety guard. */
    private fun scheduleWifiRecovery(unit: BluetoothDevice) {
        if (destroying || disconnected == unit || session != null || wifiRecoveryUnit != unit || pendingRelink != null) return
        if (!bluetooth.isLinked(unit)) {
            status("Waiting for BMW Bluetooth before Wi-Fi retry", true)
            return
        }
        val delay = (wifiRetryAt - now()).coerceAtLeast(0L)
        status("Recovering BMW Wi-Fi connection", true)
        val task = Runnable {
            pendingRelink = null
            if (destroying || session != null || disconnected == unit || wifiRecoveryUnit != unit || !bluetooth.isLinked(unit)) return@Runnable
            if (Variant.blocker(this) != null) {
                cancelWifiRecovery()
                latchGuard(unit)
                return@Runnable
            }
            if (!Native.resetConnectionGuard()) {
                wifiRetryAt = now() + 3000L
                scheduleWifiRecovery(unit)
                return@Runnable
            }
            guardLatched = false
            gaveUpOn = null
            Log.i(TAG, "BMW TEST 29: Wi-Fi timeout recovery; cleaned session rearmed")
            bluetooth.dial(unit)
            // If RFCOMM fails before handing off a session, try again while linked.
            wifiRetryAt = now() + 5000L
        }
        pendingRelink = task
        handler.postDelayed(task, delay)
    }

    /** [Bluetooth.relink], held back so sessions that fail fast can't cycle the link nonstop. */
    private fun relinkAfterSession(unit: BluetoothDevice) {
        while (relinks.isNotEmpty() && now() - relinks.first() >= RELINK_WINDOW_MS) relinks.removeFirst()
        val delay = if (relinks.size < MAX_RELINKS) 0L else relinks.first() + RELINK_WINDOW_MS - now()
        if (delay > 0) status("Trying ${name(unit)} again in ${(delay + 999) / 1000} s")
        val relink = Runnable {
            pendingRelink = null
            if (session != null) return@Runnable
            relinks.addLast(now())
            bluetooth.relink(unit)
        }
        pendingRelink = relink
        handler.postDelayed(relink, delay)
    }

    private fun codec() = when (Variant.setting(this, "codec", "auto")) {
        "h264" -> Native.CODEC_H264
        "hevc" -> Native.CODEC_HEVC
        else -> Native.CODEC_AUTO
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                Variant.onStopRequested(this)
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_RETRY -> handler.post(::retry)
            ACTION_DISCONNECT -> handler.post(::disconnect)
        }
        return Variant.onStartCommand(this, intent)
    }

    /** Re-declare the foreground service with more types, once their consent is in hand. */
    fun promote(foregroundServiceTypes: Int) {
        startForeground(NOTIFICATION_ID, notification.build(), foregroundServiceTypes)
    }

    override fun onDestroy() {
        destroying = true
        handler.removeCallbacks(watch)
        pendingRelink?.let(handler::removeCallbacks)
        handler.post {
            // Cleared first, so the session's end isn't taken for a dropped one and relinked.
            val stopping = session
            session = null
            stopping?.stop()
            bluetooth.stop()
            wifi.leave()
            // After leave(), so the variant's own teardown follows the WiFi being handed back.
            Variant.onServiceDestroyed(this)
            thread.quitSafely()
        }
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
