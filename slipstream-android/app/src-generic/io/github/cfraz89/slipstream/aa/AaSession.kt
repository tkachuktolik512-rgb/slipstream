// Adapted from OpenCfMoto and headunit-revived (AGPL-3.0): aap/AapTransport.kt, aap/AapControl.kt,
// aap/AapMessageHandlerType.kt, protocol/messages/ServiceDiscoveryResponse.kt, aa/AaInput.kt.
package io.github.cfraz89.slipstream.aa

import android.os.SystemClock
import android.content.Context
import io.github.cfraz89.slipstream.MediaObservation
import java.io.ByteArrayOutputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicBoolean
import io.github.cfraz89.slipstream.ScreenStream
import android.util.SparseIntArray
import io.github.cfraz89.slipstream.aa.proto.Common
import io.github.cfraz89.slipstream.aa.proto.Control
import io.github.cfraz89.slipstream.aa.proto.Input
import io.github.cfraz89.slipstream.aa.proto.Media
import io.github.cfraz89.slipstream.aa.proto.Sensors
import io.github.cfraz89.slipstream.aa.proto.Control.Service.MediaSinkService.VideoConfiguration

/**
 * What the head unit asks Android Auto for: a coded frame of [frameWidth]x[frameHeight] whose
 * centre, short of the margins, is the head unit's picture.
 */
class AaGeometry(
    val resolution: VideoConfiguration.VideoCodecResolutionType,
    val frameWidth: Int,
    val frameHeight: Int,
    val marginWidth: Int,
    val marginHeight: Int,
    val density: Int,
)

/**
 * One Android Auto connection, with Slipstream as the head unit: answers its control messages,
 * offers video, touch, keys, sensors and the audio and microphone it won't start without, and
 * hands the video to [decoder]. TEST17A observes stereo media locally; no audio is forwarded to BMW.
 */
class AaSession(
    private val link: AapLink,
    private val decoder: VideoDecoder,
    private val geometry: AaGeometry,
    private val audio: ScreenStream?,
    private val context: Context,
    private val onEnded: () -> Unit,
) {
    companion object {
        /** Android keycodes, which Android Auto takes as they are. */
        val KEYCODES = intArrayOf(3, 4, 19, 20, 21, 22, 23, 84, 85, 87, 88, 126, 127)
        private const val SENSOR_NIGHT = 10
    }

    private val sessionIds = SparseIntArray()
    // TEST17A: bounded, ephemeral PCM diagnostics. No audio files, no playback
    // loopback and no new CarPlay audio SETUP. Counts reflect received data.
    private var mediaActive = false
    private var fragment: ByteArrayOutputStream? = null
    private var fragmentDiscard = false
    private var mediaPackets = 0L
    private var mediaBytes = 0L
    private var forwardedPackets = 0L
    private var nonzeroSamples = 0L
    private var invalidPackets = 0L
    private var ackWrites = 0L
    private var ackFailures = 0L
    private var peakLeft = 0
    private var peakRight = 0
    private var lastMediaLog = 0L
    @Volatile private var running = false
    @Volatile private var protocolReady = false
    @Volatile private var phase = "NEW"
    @Volatile var videoReadySinceMs = 0L
        private set
    private val ended = AtomicBoolean(false)
    private val finished = CountDownLatch(1)
    private var reader: Thread? = null
    /** Down pointers in the order they went down, with their last position. */
    private val pointers = LinkedHashMap<Int, Pair<Int, Int>>()

    fun start() {
        running = true
        phase = "HANDSHAKE"
        decoder.onNeedKeyframe = ::refocus
        reader = Thread({
            try {
                if (!link.handshake()) return@Thread
                if (!running) return@Thread
                protocolReady = true
                phase = "AUTH_COMPLETE"
                AaLog.i("TEST23 AA authenticated playerState=${playerState()}")
                while (running) {
                    val message = link.read() ?: break
                    try {
                        handle(message)
                    } catch (e: Exception) {
                        AaLog.e("Couldn't handle a message on channel ${message.channel}", e)
                    }
                }
            } catch (e: Exception) {
                AaLog.e("TEST23 AA session failed phase=$phase", e)
            } finally {
                end()
            }
        }, "slipstream-aa").apply { start() }
    }

    /** The dialler waits for complete cleanup before creating another engine. */
    fun awaitEnd() = finished.await()
    val isFinished get() = finished.count == 0L

    // Only the playback state is logged; never titles, artists or app names.
    private fun playerState(): String = when (runCatching { MediaObservation.read(context)?.status }.getOrNull()) {
        0 -> "STOPPED"
        1 -> "PLAYING"
        2 -> "PAUSED"
        else -> "UNKNOWN"
    }

    fun stop() {
        // Preserve the normal AA goodbye on a user-initiated stop, but do
        // not block the caller on a dead peer or send it after a TLS failure.
        val graceful = running && protocolReady
        running = false
        if (graceful) {
            val goodbye = Thread({ link.sendEncrypted(byebye()) }, "slipstream-aa-goodbye")
            goodbye.start()
            try { goodbye.join(150) } catch (e: InterruptedException) {
                Thread.currentThread().interrupt()
            }
        }
        link.close()
        if (Thread.currentThread() !== reader) {
            try { reader?.join(2000) } catch (e: InterruptedException) {
                Thread.currentThread().interrupt()
            }
        }
    }

    private fun end() {
        if (!ended.compareAndSet(false, true)) return
        running = false
        protocolReady = false
        link.close()
        decoder.onNeedKeyframe = null
        try {
            decoder.stop()
        } catch (e: Exception) {
            AaLog.e("TEST23 AA decoder cleanup", e)
        } finally {
            try {
                synchronized(this) {
                    mediaActive = false
                    fragment = null
                    fragmentDiscard = false
                    sessionIds.clear()
                    pointers.clear()
                    audio?.flushMediaAudio()
                    mediaSummary("end")
                }
            } finally {
                AaLog.i("Session ended; TEST23 AA last phase=$phase")
                try { onEnded() } finally { finished.countDown() }
            }
        }
    }

    private fun send(message: AapMessage): Boolean =
        running && protocolReady && link.sendEncrypted(message)

    /** Video focus dropped and taken back, which Android Auto answers with a keyframe. */
    private fun refocus() {
        send(videoFocus(gain = false, unsolicited = false))
        Thread {
            SystemClock.sleep(100)
            send(videoFocus(gain = true, unsolicited = true))
        }.start()
    }

    private fun handle(message: AapMessage) {
        val type = message.type
        if (message.channel == Channel.VIDEO && decoder.process(message)) {
            if (type == Media.MsgType.MEDIA_MESSAGE_DATA_VALUE || type == Media.MsgType.MEDIA_MESSAGE_CODEC_CONFIG_VALUE) {
                send(mediaAck(message.channel, sessionIds.get(message.channel)))
            }
            return
        }
        if (message.channel == Channel.AUDIO1 && observeMedia(message)) return
        // Other audio channels retain their existing handling.
        if (Channel.isAudio(message.channel) && (type == 0 || type == 1)) {
            send(mediaAck(message.channel, sessionIds.get(message.channel)))
            return
        }
        if (type == Control.ControlMsgType.MESSAGE_CHANNEL_OPEN_REQUEST_VALUE) {
            send(
                AapMessage(
                    message.channel, Control.ControlMsgType.MESSAGE_CHANNEL_OPEN_RESPONSE_VALUE,
                    Control.ChannelOpenResponse.newBuilder().setStatus(Common.MessageStatus.STATUS_SUCCESS).build(),
                ),
            )
            if (message.channel == Channel.AUDIO1) AaLog.i("BMW TEST 17A: AA MEDIA channel opened")
            if (message.channel == Channel.SENSOR) {
                send(drivingStatus(Sensors.SensorBatch.DrivingStatusData.Status.UNRESTRICTED))
            }
            return
        }
        when (message.channel) {
            Channel.CONTROL -> control(message)
            Channel.SENSOR -> sensor(message)
            Channel.INPUT -> if (type == Input.MsgType.BINDINGREQUEST_VALUE) {
                send(
                    AapMessage(
                        message.channel, Input.MsgType.BINDINGRESPONSE_VALUE,
                        Input.BindingResponse.newBuilder().setStatus(Common.MessageStatus.STATUS_SUCCESS).build(),
                    ),
                )
            }
            else -> if (message.channel == Channel.VIDEO || message.channel == Channel.MIC || Channel.isAudio(message.channel)) {
                media(message)
            }
        }
    }

    @Synchronized
    private fun mediaSummary(reason: String) {
        AaLog.i("BMW TEST 17A: AA MEDIA $reason packets=$mediaPackets bytes=$mediaBytes frames=${mediaBytes / 4} nonzeroSamples=$nonzeroSamples peakL=$peakLeft peakR=$peakRight invalid=$invalidPackets forwarded=$forwardedPackets ackWrites=$ackWrites ackFailures=$ackFailures")
    }

    @Synchronized
    private fun observeMedia(message: AapMessage): Boolean {
        val flags = message.flags.toInt() and 0xff
        val maxPcm = 38400 // 200 ms at 48 kHz/16-bit/stereo
        fun ack() {
            if (send(mediaAck(message.channel, sessionIds.get(message.channel)))) ackWrites++
            else ackFailures++
        }
        fun count(bytes: ByteArray, offset: Int, size: Int) {
            if (!mediaActive || offset < 0 || size !in 4..maxPcm || size % 4 != 0 ||
                offset > bytes.size - size) {
                invalidPackets++
                return
            }
            // Only aggregate measurements are retained; never log PCM or song content.
            var i = offset
            while (i < offset + size) {
                val l = ((bytes[i].toInt() and 255) or (bytes[i+1].toInt() shl 8)).toShort().toInt()
                val r = ((bytes[i+2].toInt() and 255) or (bytes[i+3].toInt() shl 8)).toShort().toInt()
                if (l != 0) nonzeroSamples++
                if (r != 0) nonzeroSamples++
                peakLeft = maxOf(peakLeft, kotlin.math.abs(l))
                peakRight = maxOf(peakRight, kotlin.math.abs(r))
                i += 4
            }
            if (mediaPackets == 0L) {
                phase = "PCM_RECEIVED"
                AaLog.i("TEST23 AA phase FIRST_PCM playerState=${playerState()}")
            }
            mediaPackets++
            mediaBytes += size.toLong()
            if (audio?.pushMediaAudio(bytes, offset, size) == true) forwardedPackets++
        }
        fun report() {
            val now = SystemClock.elapsedRealtime()
            if (lastMediaLog == 0L || now-lastMediaLog >= 2000L) {
                lastMediaLog = now
                mediaSummary("received")
            }
        }
        if (flags == 11 && message.type in 0..1) {
            if (fragment != null || fragmentDiscard) invalidPackets++
            fragment = null
            fragmentDiscard = false
            if (message.type == 0) {
                val offset = message.dataOffset + 8
                count(message.data, offset, message.size-offset)
            } else {
                AaLog.i("BMW TEST 17A: AA MEDIA codec config received bytes=${message.size-message.dataOffset}")
            }
            ack()
            report()
            return true
        }
        if (flags == 9 && message.type in 0..1) {
            if (fragment != null || fragmentDiscard) invalidPackets++
            fragment = null
            fragmentDiscard = true
            val offset = message.dataOffset + if (message.type == 0) 8 else 0
            if (message.type == 0 && mediaActive && message.size >= offset && message.size-offset <= maxPcm) {
                fragment = ByteArrayOutputStream().apply { write(message.data, offset, message.size-offset) }
                fragmentDiscard = false
            }
            return true
        }
        if (flags == 8 || flags == 10) {
            val buf = fragment
            if (buf != null && message.size <= maxPcm-buf.size()) buf.write(message.data,0,message.size)
            else {
                fragment = null
                fragmentDiscard = true
            }
            if (flags == 10) {
                val complete = fragment?.toByteArray()
                if (complete != null) count(complete,0,complete.size) else invalidPackets++
                fragment = null
                fragmentDiscard = false
                ack()
                report()
            }
            return true
        }
        return false
    }

    private fun control(message: AapMessage) {
        when (message.type) {
            Control.ControlMsgType.MESSAGE_SERVICE_DISCOVERY_REQUEST_VALUE -> {
                val request = message.parse(Control.ServiceDiscoveryRequest.newBuilder()).build()
                AaLog.i("Service discovery from ${request.phoneName}")
                if (send(discovery())) {
                    phase = "DISCOVERY"
                    AaLog.i("TEST23 AA phase DISCOVERY_RESPONSE")
                }
            }
            Control.ControlMsgType.MESSAGE_PING_REQUEST_VALUE -> send(
                AapMessage(
                    message.channel, Control.ControlMsgType.MESSAGE_PING_RESPONSE_VALUE,
                    Control.PingResponse.newBuilder().setTimestamp(System.nanoTime()).build(),
                ),
            )
            Control.ControlMsgType.MESSAGE_NAV_FOCUS_REQUEST_VALUE -> send(
                AapMessage(
                    message.channel, Control.ControlMsgType.MESSAGE_NAV_FOCUS_NOTIFICATION_VALUE,
                    Control.NavFocusNotification.newBuilder().setFocusType(Control.NavFocusType.NAV_FOCUS_PROJECTED).build(),
                ),
            )
            Control.ControlMsgType.MESSAGE_BYEBYE_REQUEST_VALUE -> {
                AaLog.i("Android Auto said goodbye")
                send(
                    AapMessage(
                        message.channel, Control.ControlMsgType.MESSAGE_BYEBYE_RESPONSE_VALUE,
                        Control.ByeByeResponse.newBuilder().build(),
                    ),
                )
                running = false
                link.close()
            }
            Control.ControlMsgType.MESSAGE_BYEBYE_RESPONSE_VALUE -> {
                running = false
                link.close()
            }
            Control.ControlMsgType.MESSAGE_AUDIO_FOCUS_REQUEST_VALUE -> {
                // Preserve existing focus policy; log requests separately from actual received PCM.
                val request = message.parse(Control.AudioFocusRequestNotification.newBuilder()).build()
                android.util.Log.i("slipstream", "BMW TEST 17A: AA audio focus request=${request.request}")
                val state = when (request.request) {
                    Control.AudioFocusRequestNotification.AudioFocusRequestType.GAIN ->
                        Control.AudioFocusNotification.AudioFocusStateType.STATE_GAIN
                    Control.AudioFocusRequestNotification.AudioFocusRequestType.GAIN_TRANSIENT ->
                        Control.AudioFocusNotification.AudioFocusStateType.STATE_GAIN_TRANSIENT
                    Control.AudioFocusRequestNotification.AudioFocusRequestType.GAIN_TRANSIENT_MAY_DUCK ->
                        Control.AudioFocusNotification.AudioFocusStateType.STATE_GAIN_TRANSIENT_GUIDANCE_ONLY
                    else -> Control.AudioFocusNotification.AudioFocusStateType.STATE_LOSS
                }
                if (state == Control.AudioFocusNotification.AudioFocusStateType.STATE_LOSS) {
                    // A real AA focus loss invalidates old buffered PCM. Keep
                    // the session and normal focus negotiation; never force PLAY.
                    synchronized(this) {
                        fragment = null
                        fragmentDiscard = false
                        audio?.flushMediaAudio()
                    }
                    AaLog.i("TEST25 AA focus loss; stale PCM flushed")
                }
                val sent = send(
                    AapMessage(
                        message.channel, Control.ControlMsgType.MESSAGE_AUDIO_FOCUS_NOTIFICATION_VALUE,
                        Control.AudioFocusNotification.newBuilder().setFocusState(state).build(),
                    ),
                )
                AaLog.i("TEST23 AA focus response=$state sent=$sent playerState=${playerState()}")
                io.github.cfraz89.slipstream.AudioRoutingDiagnostics.request(context)
            }
        }
    }

    private fun sensor(message: AapMessage) {
        if (message.type != Sensors.SensorsMsgType.SENSOR_STARTREQUEST_VALUE) return
        val request = message.parse(Sensors.SensorRequest.newBuilder()).build()
        send(
            AapMessage(
                message.channel, Sensors.SensorsMsgType.SENSOR_STARTRESPONSE_VALUE,
                Sensors.SensorResponse.newBuilder().setStatus(Common.MessageStatus.STATUS_SUCCESS).build(),
            ),
        )
        if (request.type.number == SENSOR_NIGHT) send(nightMode(false))
    }

    private fun media(message: AapMessage) {
        when (message.type) {
            Media.MsgType.MEDIA_MESSAGE_SETUP_VALUE -> {
                if (message.channel == Channel.AUDIO1) AaLog.i("BMW TEST 17A: AA MEDIA setup request")
                send(
                    AapMessage(
                        message.channel, Media.MsgType.MEDIA_MESSAGE_CONFIG_VALUE,
                        Media.Config.newBuilder()
                            .setStatus(Media.Config.ConfigStatus.STATUS_READY)
                            .setMaxUnacked(if (message.channel == Channel.VIDEO) 12 else 16)
                            .addConfigurationIndices(0)
                            .build(),
                    ),
                )
                // No projection screen to wait for: the encoder's surface is always ready.
                if (message.channel == Channel.VIDEO && send(videoFocus(gain = true, unsolicited = true))) {
                    if (videoReadySinceMs == 0L) videoReadySinceMs = SystemClock.elapsedRealtime()
                    phase = "VIDEO_CONFIGURED"
                    AaLog.i("TEST23 AA phase VIDEO_CONFIGURED")
                }
            }
            Media.MsgType.MEDIA_MESSAGE_START_VALUE -> {
                val start = message.parse(Media.Start.newBuilder()).build()
                sessionIds.put(message.channel, start.sessionId)
                if (message.channel == Channel.AUDIO1) synchronized(this) {
                    fragment = null
                    fragmentDiscard = false
                    audio?.flushMediaAudio()
                    mediaActive = start.configurationIndex == 0
                    if (mediaActive) phase = "MEDIA_STARTED"
                    AaLog.i("BMW TEST 17A: AA MEDIA start session=${start.sessionId} config=${start.configurationIndex} active=$mediaActive")
                }
            }
            Media.MsgType.MEDIA_MESSAGE_STOP_VALUE -> {
                if (message.channel == Channel.AUDIO1) synchronized(this) {
                    mediaActive = false
                    fragment = null
                    fragmentDiscard = false
                    audio?.flushMediaAudio()
                    mediaSummary("stop")
                    io.github.cfraz89.slipstream.AudioRoutingDiagnostics.request(context)
                }
            }
            Media.MsgType.MEDIA_MESSAGE_VIDEO_FOCUS_REQUEST_VALUE -> {
                val request = message.parse(Media.VideoFocusRequestNotification.newBuilder()).build()
                when (request.mode) {
                    // Exit, in Android Auto.
                    Media.VideoFocusMode.VIDEO_FOCUS_NATIVE -> {
                        AaLog.i("Android Auto exited")
                        stop()
                    }
                    Media.VideoFocusMode.VIDEO_FOCUS_PROJECTED -> send(videoFocus(gain = true, unsolicited = false))
                    else -> {}
                }
            }
        }
    }

    private fun discovery(): AapMessage {
        val pcm16k = Media.AudioConfiguration.newBuilder()
            .setSampleRate(16000).setNumberOfBits(16).setNumberOfChannels(1).build()
        val services = listOf(
            Control.Service.newBuilder().setId(Channel.SENSOR).setSensorSourceService(
                Control.Service.SensorSourceService.newBuilder()
                    .addSensors(Control.Service.SensorSourceService.Sensor.newBuilder().setType(Sensors.SensorType.DRIVING_STATUS))
                    .addSensors(Control.Service.SensorSourceService.Sensor.newBuilder().setType(Sensors.SensorType.NIGHT)),
            ).build(),
            Control.Service.newBuilder().setId(Channel.VIDEO).setMediaSinkService(
                Control.Service.MediaSinkService.newBuilder()
                    .setAvailableType(Media.MediaCodecType.MEDIA_CODEC_VIDEO_H264_BP)
                    .setAudioType(Media.AudioStreamType.NONE)
                    .setAvailableWhileInCall(true)
                    .addVideoConfigs(
                        VideoConfiguration.newBuilder()
                            .setCodecResolution(geometry.resolution)
                            .setFrameRate(VideoConfiguration.VideoFrameRateType._30)
                            .setMarginWidth(geometry.marginWidth)
                            .setMarginHeight(geometry.marginHeight)
                            .setDensity(geometry.density)
                            .setVideoCodecType(Media.MediaCodecType.MEDIA_CODEC_VIDEO_H264_BP),
                    ),
            ).build(),
            Control.Service.newBuilder().setId(Channel.INPUT).setInputSourceService(
                Control.Service.InputSourceService.newBuilder()
                    .addAllKeycodesSupported(KEYCODES.toList())
                    .setTouchscreen(
                        Control.Service.InputSourceService.TouchConfig.newBuilder()
                            .setWidth(geometry.frameWidth).setHeight(geometry.frameHeight),
                    ),
            ).build(),
            Control.Service.newBuilder().setId(Channel.AUDIO1).setMediaSinkService(
                Control.Service.MediaSinkService.newBuilder()
                    .setAvailableType(Media.MediaCodecType.MEDIA_CODEC_AUDIO_PCM)
                    .setAudioType(Media.AudioStreamType.MEDIA)
                    .addAudioConfigs(Media.AudioConfiguration.newBuilder()
                        .setSampleRate(48000).setNumberOfBits(16).setNumberOfChannels(2)),
            ).build(),
            // Android Auto drops a head unit with no audio sink or microphone.
            Control.Service.newBuilder().setId(Channel.AUDIO2).setMediaSinkService(
                Control.Service.MediaSinkService.newBuilder()
                    .setAvailableType(Media.MediaCodecType.MEDIA_CODEC_AUDIO_PCM)
                    .setAudioType(Media.AudioStreamType.SYSTEM)
                    .addAudioConfigs(pcm16k),
            ).build(),
            Control.Service.newBuilder().setId(Channel.MIC).setMediaSourceService(
                Control.Service.MediaSourceService.newBuilder()
                    .setType(Media.MediaCodecType.MEDIA_CODEC_AUDIO_PCM)
                    .setAudioConfig(pcm16k),
            ).build(),
        )
        AaLog.i("BMW TEST 17B: offer AA MEDIA channel 4 PCM 48000 Hz 16-bit stereo; gated bridge")
        val info = Common.HeadUnitInfo.newBuilder()
            .setMake("Slipstream").setModel("Slipstream").setYear("2026").setVehicleId("slipstream")
            .setHeadUnitMake("Slipstream").setHeadUnitModel("Slipstream")
            .setHeadUnitSoftwareBuild("1").setHeadUnitSoftwareVersion("1")
            .setVehicleType(3)
            .build()
        return AapMessage(
            Channel.CONTROL, Control.ControlMsgType.MESSAGE_SERVICE_DISCOVERY_RESPONSE_VALUE,
            Control.ServiceDiscoveryResponse.newBuilder()
                .addAllServices(services)
                .setMake(info.make).setModel(info.model).setYear(info.year).setVehicleId(info.vehicleId)
                .setDriverPosition(Control.DriverPosition.DRIVER_POSITION_LEFT)
                .setHeadUnitMake(info.headUnitMake).setHeadUnitModel(info.headUnitModel)
                .setHeadUnitSoftwareBuild(info.headUnitSoftwareBuild)
                .setHeadUnitSoftwareVersion(info.headUnitSoftwareVersion)
                .setCanPlayNativeMediaDuringVr(false)
                .setHideProjectedClock(false)
                .setDisplayName("Slipstream")
                .setHeadunitInfo(info)
                .build(),
        )
    }

    /** A key press or release, as an Android keycode. */
    fun key(code: Int, down: Boolean) {
        if (code !in KEYCODES) return
        val keys = Input.KeyEvent.newBuilder()
            .addKeys(Input.Key.newBuilder().setKeycode(code).setDown(down).setMetastate(0).setLongpress(false))
        send(input(Input.InputReport.newBuilder().setKeyEvent(keys)))
    }

    /**
     * A finger in the coded frame's pixels, [action] a [io.github.cfraz89.slipstream.Touch] one.
     * Every event carries every finger down, the second and later going down and up as pointer
     * actions, so Maps can pinch.
     */
    @Synchronized
    fun touch(action: Int, pointer: Int, x: Int, y: Int) {
        val pointerAction = when (action) {
            io.github.cfraz89.slipstream.Touch.DOWN, io.github.cfraz89.slipstream.Touch.MOVE -> {
                val isNew = !pointers.containsKey(pointer)
                pointers[pointer] = x to y
                when {
                    !isNew -> Input.TouchEvent.PointerAction.TOUCH_ACTION_MOVE
                    pointers.size == 1 -> Input.TouchEvent.PointerAction.TOUCH_ACTION_DOWN
                    else -> Input.TouchEvent.PointerAction.TOUCH_ACTION_POINTER_DOWN
                }
            }
            io.github.cfraz89.slipstream.Touch.UP -> {
                if (!pointers.containsKey(pointer)) return
                pointers[pointer] = x to y
                if (pointers.size == 1) {
                    Input.TouchEvent.PointerAction.TOUCH_ACTION_UP
                } else {
                    Input.TouchEvent.PointerAction.TOUCH_ACTION_POINTER_UP
                }
            }
            else -> return
        }
        val event = Input.TouchEvent.newBuilder()
            .setAction(pointerAction)
            .setActionIndex(pointers.keys.indexOf(pointer).coerceAtLeast(0))
        for ((id, pos) in pointers) {
            event.addPointerData(Input.TouchEvent.Pointer.newBuilder().setX(pos.first).setY(pos.second).setPointerId(id))
        }
        if (action == io.github.cfraz89.slipstream.Touch.UP) pointers.remove(pointer)
        send(input(Input.InputReport.newBuilder().setTouchEvent(event)))
    }

    /** Stamped in nanoseconds since boot; in microseconds every event looks long stale. */
    private fun input(report: Input.InputReport.Builder) = AapMessage(
        Channel.INPUT, Input.MsgType.EVENT_VALUE,
        report.setTimestamp(SystemClock.elapsedRealtimeNanos()).build(),
    )
}
