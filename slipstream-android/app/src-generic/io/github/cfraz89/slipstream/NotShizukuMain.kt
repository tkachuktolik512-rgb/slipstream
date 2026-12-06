package io.github.cfraz89.slipstream

import android.content.Context
import android.net.Uri
import android.os.Bundle
import android.os.IBinder
import android.os.Looper
import android.os.Process
import android.util.Log
import kotlin.system.exitProcess

/**
 * Explicitly launched by the owner from an authorized ADB shell, never by the normal app UID.
 * The existing typed DisplayService is reused; no generic command interface is introduced.
 */
object NotShizukuMain {
    private const val TAG = "NotShizuku"

    @JvmStatic
    fun main(args: Array<String>) {
        if (Process.myUid() != 2000) {
            System.err.println("NotShizuku: start from an authorized ADB shell (UID 2000)")
            exitProcess(1)
        }
        try {
            if (Looper.getMainLooper() == null) {
                @Suppress("DEPRECATION")
                Looper.prepareMainLooper()
            }
            val activityThread = Class.forName("android.app.ActivityThread")
            val thread = activityThread.getMethod("systemMain").invoke(null)
            val system = activityThread.getMethod("getSystemContext").invoke(thread) as Context
            val app = system.createPackageContext(
                Variant.APP_ID, Context.CONTEXT_INCLUDE_CODE or Context.CONTEXT_IGNORE_SECURITY,
            )
            val shell = system.createPackageContext("com.android.shell", 0)
            val display = DisplayService(app, app.applicationInfo.uid)
            val payload = Bundle().apply {
                putBinder(NotShizukuBridge.SERVICE, display)
            }
            val reply = shell.contentResolver.call(
                Uri.parse("content://" + NotShizukuBridge.AUTHORITY),
                NotShizukuBridge.ATTACH, null, payload,
            )
            val owner: IBinder = reply?.getBinder(NotShizukuBridge.OWNER)
                ?: error("App rejected the NotShizuku registration; open the app first")
            owner.linkToDeath({
                Log.i(TAG, "NotShizuku owner exited")
                try { display.destroy() } finally { exitProcess(0) }
            }, 0)
            Log.i(TAG, "NOTSHIZUKU TEST01: running uid=2000")
            println("NOTSHIZUKU TEST01: running uid=2000")
            Looper.loop()
            display.destroy()
        } catch (e: Throwable) {
            Log.e(TAG, "NotShizuku start failed", e)
            e.printStackTrace()
            exitProcess(1)
        }
    }
}
