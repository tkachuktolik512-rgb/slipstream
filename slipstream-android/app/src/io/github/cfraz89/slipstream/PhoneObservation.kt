package io.github.cfraz89.slipstream

import android.Manifest
import android.app.role.RoleManager
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Handler
import android.os.HandlerThread
import android.provider.Settings
import android.telecom.TelecomManager
import android.telephony.ServiceState
import android.telephony.SubscriptionManager
import android.telephony.TelephonyCallback
import android.telephony.TelephonyManager
import android.util.Log
import java.util.concurrent.Executor

/**
 * TEST28: ordinary Android permissions only. No contact/call-log access, no
 * default dialer replacement, no microphone, and no fabricated per-call IDs.
 * This worker never blocks the AA, Bluetooth or CarPlay session threads.
 */
class PhoneObservation(context: Context, private val handle: Long, private val headUnitAddress: String?) {
    companion object {
        const val ENABLED = "bmw_telephony_experiment"
        private const val TAG = "slipstream"
        fun enabled(context: Context) = Profiles.prefs(context).getBoolean(ENABLED, false)
    }
    private val app = context.applicationContext
    private val thread = HandlerThread("slipstream-telephony").apply { start() }
    private val handler = Handler(thread.looper)
    @Volatile private var closed = false
    private var registered: TelephonyManager? = null
    private var attemptedSubscription: Int? = null
    private var callbackState: Int? = null
    private var lastDiagnostic = ""
    private var lastRouteDiagnostic = ""
    private val callback = object : TelephonyCallback(), TelephonyCallback.CallStateListener {
        override fun onCallStateChanged(state: Int) {
            callbackState = state
            if (!closed) sample()
        }
    }
    private val tick = object : Runnable {
        override fun run() {
            if (closed) return
            sample()
            handler.postDelayed(this, 2000)
        }
    }

    init { handler.post(tick) }

    private fun <T> read(block: () -> T): T? = try {
        block()
    } catch (_: RuntimeException) { null }

    private fun flag(value: Boolean?): Int = when (value) {
        true -> 1
        false -> 0
        null -> -1
    }

    private fun unregister() {
        registered?.let { read { it.unregisterTelephonyCallback(callback) } }
        registered = null
        attemptedSubscription = null
        callbackState = null
    }

    private fun sample() {
        if (closed) return
        try {
            if (!enabled(app)) {
                if (attemptedSubscription != null) unregister()
                Native.updateTelephony(handle, false, -1, -1, -1, -1, null, -1)
                diagnostic("disabled")
                return
            }
            val permission = app.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) ==
                PackageManager.PERMISSION_GRANTED
            val base = app.getSystemService(TelephonyManager::class.java)
            val sub = SubscriptionManager.getDefaultVoiceSubscriptionId()
            val manager = if (base != null && SubscriptionManager.isValidSubscriptionId(sub)) {
                read { base.createForSubscriptionId(sub) }
            } else null
            if (!permission || manager == null) {
                if (attemptedSubscription != null) unregister()
            } else if (attemptedSubscription != sub) {
                unregister()
                attemptedSubscription = sub
                if (read {
                    manager.registerTelephonyCallback(Executor { task -> handler.post(task) }, callback)
                    true
                } == true) registered = manager
            }

            val telecom = app.getSystemService(TelecomManager::class.java)
            val inCall = if (permission && telecom != null) read { telecom.isInCall } else null
            // OFFHOOK includes dialing/active/held; don't turn it into a fake ACTIVE call.
            val coarse = if (permission && manager != null) {
                read { manager.callStateForSubscription } ?: callbackState
            } else null
            val idle = when {
                inCall == true || coarse == TelephonyManager.CALL_STATE_OFFHOOK ||
                    coarse == TelephonyManager.CALL_STATE_RINGING -> false
                inCall == false && coarse == TelephonyManager.CALL_STATE_IDLE -> true
                else -> null
            }
            val cellular = read { app.packageManager.hasSystemFeature(PackageManager.FEATURE_TELEPHONY) }
            val airplane = read {
                when (Settings.Global.getInt(app.contentResolver, Settings.Global.AIRPLANE_MODE_ON, -1)) {
                    0 -> false
                    1 -> true
                    else -> null
                }
            }
            val strength = if (cellular == true && manager != null) {
                // Android's 0..4 levels normalized to iAP2's 0..5 bars.
                if (airplane == true) 0 else read { manager.signalStrength?.level }
                    ?.takeIf { it in 0..4 }?.let { (it * 5 + 2) / 4 }
            } else null
            val service = if (cellular == true && manager != null) read { manager.serviceState } else null
            val registration = when (service?.state) {
                ServiceState.STATE_IN_SERVICE -> if (service?.roaming == true) 5 else 4
                ServiceState.STATE_POWER_OFF, ServiceState.STATE_OUT_OF_SERVICE -> 1
                ServiceState.STATE_EMERGENCY_ONLY -> 6
                else -> null
            }
            val carrier = if (cellular == true && manager != null) read { manager.networkOperatorName }
                ?.takeIf { it.isNotBlank() && it.length <= 128 && !it.contains('\u0000') } else null
            Native.updateTelephony(handle, true, flag(idle), strength ?: -1, registration ?: -1,
                flag(airplane), carrier, flag(cellular))
            val manageCalls = if (telecom != null) read { telecom.hasManageOngoingCallsPermission() } else null
            val managed = if (permission && telecom != null) read { telecom.isInManagedCall } else null
            val dialerRole = read { app.getSystemService(RoleManager::class.java)?.isRoleHeld(RoleManager.ROLE_DIALER) }
            val coarseName = when (coarse) {
                TelephonyManager.CALL_STATE_IDLE -> "IDLE"
                TelephonyManager.CALL_STATE_RINGING -> "RINGING"
                TelephonyManager.CALL_STATE_OFFHOOK -> "OFFHOOK"
                else -> "UNKNOWN"
            }
            observeCommunicationRoute(idle)
            diagnostic("permission=$permission manageOngoingCalls=$manageCalls dialerRole=$dialerRole managedCall=$managed coarse=$coarseName callback=${registered != null} idleKnown=${idle != null} busy=${idle == false} " +
                "signalKnown=${strength != null} registrationKnown=${registration != null} carrierKnown=${carrier != null}")
        } catch (_: RuntimeException) {
            Native.updateTelephony(handle, false, -1, -1, -1, -1, null, -1)
            diagnostic("observation unavailable")
        }
    }

    // C: observe, never force a route. A normal paired HFP endpoint is the only
    // currently plausible bidirectional phone path without privileged PCM access.
    private fun observeCommunicationRoute(idle: Boolean?) {
        val audio = app.getSystemService(AudioManager::class.java) ?: return
        val available = read { audio.availableCommunicationDevices } ?: return
        val selected = read { audio.communicationDevice }
        val sco = available.filter { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO }
        val known = sco.filter { it.address.isNotBlank() }
        val match = if (headUnitAddress != null && known.isNotEmpty())
            known.any { it.address.equals(headUnitAddress, ignoreCase = true) } else null
        val selectedMatch = if (headUnitAddress != null && selected != null && selected.address.isNotBlank())
            selected.address.equals(headUnitAddress, ignoreCase = true) else null
        val detail = "busy=${idle == false} mode=${read { audio.mode }} scoAvailable=${sco.isNotEmpty()} " +
            "bmwScoMatch=$match selectedType=${selected?.type} selectedBmw=$selectedMatch"
        if (detail != lastRouteDiagnostic) {
            lastRouteDiagnostic = detail
            Log.i(TAG, "BMW TEST 28: HFP route observation $detail")
        }
    }

    private fun diagnostic(value: String) {
        if (lastDiagnostic != value) {
            lastDiagnostic = value
            Log.i(TAG, "BMW TEST 28: telephony observation $value")
            // No per-call identity or actions are inferred from coarse Telecom state.
            Log.i(TAG, "BMW TEST 29: Telecom role and coarse state observed; no call control assumed")
        }
    }

    fun close() {
        closed = true
        handler.removeCallbacks(tick)
        handler.post {
            unregister()
            Native.updateTelephony(handle, false, -1, -1, -1, -1, null, -1)
            thread.quitSafely()
        }
    }
}
