package io.github.cfraz89.slipstream

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.Binder
import android.os.Bundle
import android.os.IBinder
import android.os.RemoteException
import android.util.Log

/** One application-local reference to the explicitly started shell service. */
internal object NotShizukuBridge {
    private const val TAG = "NotShizuku"
    internal const val AUTHORITY = "io.github.cfraz89.slipstream.notshizuku"
    internal const val ATTACH = "attach"
    internal const val SERVICE = "service"
    internal const val OWNER = "owner"

    private val owner = Binder()
    private var remote: IBinder? = null

    @Synchronized
    fun service(): IDisplayService? =
        remote?.takeIf { it.isBinderAlive && it.pingBinder() }?.let(IDisplayService.Stub::asInterface)

    fun available(): Boolean = service() != null

    @Synchronized
    fun attach(binder: IBinder): Bundle? {
        if (remote?.isBinderAlive == true || !binder.pingBinder()) return null
        try {
            binder.linkToDeath({
                synchronized(this) {
                    if (remote === binder) {
                        remote = null
                        Log.i(TAG, "NOTSHIZUKU TEST01: service died")
                    }
                }
            }, 0)
        } catch (e: RemoteException) {
            return null
        }
        remote = binder
        Log.i(TAG, "NOTSHIZUKU TEST01: shell Binder attached")
        return Bundle().apply { putBinder(OWNER, owner) }
    }
}

/** No file or command API: the only accepted operation is Binder registration by ADB shell. */
class NotShizukuProvider : ContentProvider() {
    override fun onCreate(): Boolean = true

    override fun call(method: String, arg: String?, extras: Bundle?): Bundle? {
        if (Binder.getCallingUid() != 2000) throw SecurityException("NotShizuku requires ADB shell")
        if (method != NotShizukuBridge.ATTACH) return null
        val binder = extras?.getBinder(NotShizukuBridge.SERVICE) ?: return null
        return NotShizukuBridge.attach(binder)
    }

    override fun query(uri: Uri, projection: Array<out String>?, selection: String?,
                       selectionArgs: Array<out String>?, sortOrder: String?): Cursor? = null
    override fun getType(uri: Uri): String? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?,
                        selectionArgs: Array<out String>?): Int = 0
}
