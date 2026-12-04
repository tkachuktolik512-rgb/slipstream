package io.github.cfraz89.slipstream

import android.content.ComponentName
import android.content.Context
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.service.notification.NotificationListenerService

/** Only the system-granted component identity is used. Notification contents
 * are never inspected, stored or transmitted by this listener. */
class MediaAccessListener : NotificationListenerService()

/** Read actual local media sessions after the user explicitly enables access.
 * No commands, playback capture, focus changes or route changes. */
object MediaObservation {
    data class Snapshot(val status: Int, val title: String?, val artist: String?,
        val duration: Long, val position: Long, val appName: String?)

    fun read(context: Context): Snapshot? {
        val manager = context.getSystemService(MediaSessionManager::class.java) ?: return null
        val component = ComponentName(context, MediaAccessListener::class.java)
        val controllers = manager.getActiveSessions(component).filter {
            it.playbackInfo?.playbackType == MediaController.PlaybackInfo.PLAYBACK_TYPE_LOCAL
        }
        // Never synthesize a state from AudioManager.isMusicActive, and do
        // not select arbitrary paused media when several apps are active.
        val playing = controllers.filter { it.playbackState?.state == PlaybackState.STATE_PLAYING }
        val controller = when {
            playing.size == 1 -> playing.single()
            playing.isNotEmpty() -> return null
            controllers.size == 1 -> controllers.single()
            else -> return null
        }
        val state = controller.playbackState ?: return null
        val status = when (state.state) {
            PlaybackState.STATE_STOPPED -> 0
            PlaybackState.STATE_PLAYING -> 1
            PlaybackState.STATE_PAUSED -> 2
            else -> return null
        }
        val meta = controller.metadata
        val duration = if (meta?.containsKey(MediaMetadata.METADATA_KEY_DURATION) == true)
            meta.getLong(MediaMetadata.METADATA_KEY_DURATION).takeIf { it >= 0 } ?: -1L
            else -1L
        val position = state.position.takeIf { it >= 0 } ?: -1L
        val title = meta?.getString(MediaMetadata.METADATA_KEY_TITLE)?.take(240)
        val artist = meta?.getString(MediaMetadata.METADATA_KEY_ARTIST)?.take(240)
        val app = try {
            val pm = context.packageManager
            pm.getApplicationLabel(pm.getApplicationInfo(controller.packageName, 0)).toString().take(240)
        } catch (_: android.content.pm.PackageManager.NameNotFoundException) {
            null
        }
        return Snapshot(status, title, artist, duration, position, app)
    }
}
