use std::net::SocketAddr;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use bytes::BytesMut;
use deku::prelude::*;

use catplay_carplay::audio::{AudioRecorder, AudioSinkBox};
use catplay_carplay::carplay_tx::{
    AirPlayTransmitter, AirPlayTransmitterBootstrap, AirPlayTransmitterProxy,
    AirPlayTransmitterProxyRef,
};
use catplay_carplay::common::AirPlayFeature;
use catplay_carplay::modes::{
    EntityEnum, Resource, ResourceConstraint, ResourceController, ResourceID,
    ResourceTransferPriority,
};
use catplay_carplay::msg::{AudioFormat, AudioType, Command, InfoMessageResponse, SiriAction, StreamType};
use catplay_carplay::rtsp_frame::{HttpStatus, RtspResult};
use catplay_carplay::screen::tx::{ScreenTransmitError, ScreenTransmitSink};
use catplay_carplay::video::{
    AvccConfig, AvccConfigExtended, EncodedVideoFrame, NalChunk, Pts, VideoView,
};
use catplay_hap::{HomekitStorageFile, HomekitStorageRef};
use eyre::{eyre, Result};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::carplay_init::{TouchEvent, TouchEventType};

pub struct EncodedFrame {
    /// Annex-B, coded slices only.
    pub data: Vec<u8>,
    /// Where each slice's start code sits in `data`, so catplay swaps those four bytes for the
    /// wire's length prefix rather than rescanning the sample to find them.
    pub nals: Vec<NalChunk>,
    /// Every IDR, not just the ones that carry a `config`: catplay refuses to (re)open a stream on
    /// anything else, and the encoder's own IDRs are usually nearer than a forced one.
    pub keyframe: bool,
    pub config: Option<AvccConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
}

impl VideoCodec {
    pub fn is_hevc(self) -> bool {
        matches!(self, Self::Hevc)
    }

    pub fn describe(self) -> &'static str {
        match self {
            Self::H264 => "H264",
            Self::Hevc => "HEVC",
        }
    }
}

// Inferred from two accessories, one taking only H264 and one only HEVC: `source_version` was the
// only field that separated them.
pub fn expects_hevc(hevc_info: bool, multi_codec: bool, source_version: &str) -> bool {
    const HEVC_FROM_SOURCE_VERSION: u32 = 400;
    let major = source_version
        .split('.')
        .next()
        .and_then(|m| m.parse::<u32>().ok())
        .unwrap_or(0);
    hevc_info || multi_codec || major >= HEVC_FROM_SOURCE_VERSION
}

pub struct AirPlayConnection {
    tx: AirPlayTransmitterProxyRef,
    pub width: u32,
    pub height: u32,
    pub max_fps: u32,
    /// Where our stream sits on the accessory's panel, when it reserves part of it for itself.
    pub view: Option<VideoView>,
    /// Whether an iPhone would send this accessory HEVC - see [`expects_hevc`].
    pub hevc_expected: bool,
    tunnel_peer: Option<crate::iap2_tunnel::TunnelPeer>,
    now_playing: Option<crate::now_playing::Feed>,
    telephony: Option<crate::telephony::Feed>,
    media_output: Option<std::sync::Arc<crate::bmw_media_output::Output>>,
}

impl AirPlayConnection {
    pub fn with_media_output(mut self, output: std::sync::Arc<crate::bmw_media_output::Output>) -> Self {
        self.media_output = Some(output);
        self
    }
    pub fn with_now_playing(mut self, feed: crate::now_playing::Feed) -> Self {
        self.now_playing = Some(feed);
        self
    }

    pub fn with_telephony(mut self, feed: crate::telephony::Feed) -> Self {
        self.telephony = Some(feed);
        self
    }

    /// Associate this WiFi session with the public certificate seen over Bluetooth.
    pub fn with_tunnel_peer(mut self, name: String, certificate: Vec<u8>) -> Self {
        self.tunnel_peer = Some(crate::iap2_tunnel::TunnelPeer { name, certificate });
        self
    }
}

/// HomeKit pairings for the whole process, so an accessory that has met us before can take
/// `/pair-verify` against stored keys instead of a full `/pair-setup`. Left unset (tests) each
/// connection gets a throwaway identity.
static HOMEKIT: OnceLock<HomekitStorageRef> = OnceLock::new();

/// Point HomeKit storage at a file, loading any pairings already in it. Corrupt or unreadable
/// storage is not fatal - catplay recovers it with a fresh identity, costing one re-pair.
pub fn init_homekit_storage(path: &Path) -> Result<()> {
    let path = path
        .to_str()
        .ok_or_else(|| eyre!("HomeKit storage path {path:?} is not UTF-8"))?;
    let storage = HomekitStorageFile::file(path).map_err(|e| eyre!("{e:?}"))?;
    tracing::info!(
        "HomeKit identity {} from {path} ({} accessory pairing(s) known)",
        storage.device_id(),
        storage.paired_ids().len()
    );
    let _ = HOMEKIT.set(storage);
    Ok(())
}

pub async fn connect_airplay(
    peer_addr: SocketAddr,
    remote_homekit_id: Option<Uuid>,
    device_id: String,
    mac_address: String,
) -> Result<AirPlayConnection> {
    let homekit = HOMEKIT
        .get()
        .cloned()
        .unwrap_or_else(HomekitStorageFile::memory);

    let remote_homekit_id = remote_homekit_id.filter(|id| homekit.find_paired_by_id(id).is_some());
    match remote_homekit_id {
        Some(id) => tracing::info!("Known HomeKit accessory {id}; expecting pair-verify"),
        None => tracing::info!("Unknown HomeKit accessory; expecting a full pair-setup"),
    }

    let bootstrap = AirPlayTransmitterBootstrap {
        homekit,
        peer_ip: peer_addr,
        controller_features: vec![],
        remote_homekit_id,
        device_id,
        mac_address,
        pair_verify_first: remote_homekit_id.is_some(),
    };

    let tx = AirPlayTransmitterProxy::connect(bootstrap).await?;
    tracing::info!("AirPlay bootstrap complete!");
    {
        let info = tx.info_cached();
        tracing::info!(
            extended_features = ?info.extended_features,
            bluetooth_ids = ?info.bluetooth_ids,
            "Accessory AirPlay features"
        );
        tracing::info!(
            manufacturer = %info.manufacturer,
            model = %info.model,
            oem_icon_label = ?info.oem_icon_label,
            "Accessory AirPlay identity"
        );
    }

    let info = tx.info_cached();
    let disp = info
        .displays
        .first()
        .ok_or_else(|| eyre!("accessory declared no display in /info"))?;
    let max_fps = disp.max_fps.unwrap_or(0);
    let disp_uuid = disp.uuid.clone();
    tracing::info!(
        "Accessory display: {}x{} @ {max_fps} fps, uuid={disp_uuid}",
        disp.width_pixels,
        disp.height_pixels
    );

    // The accessory scales the stream across its whole panel, so it is sized to the panel; a
    // reserved strip is blank rows, left by the compositor drawing the app at the view.
    let (width, height) = (disp.width_pixels, disp.height_pixels);
    let view = panel_view(&info, &disp_uuid);
    match &view {
        Some(v) => tracing::info!(
            "Accessory panel reserves part of itself: video at ({}, {}) sized {}x{}",
            v.origin_x,
            v.origin_y,
            v.width,
            v.height
        ),
        None => tracing::debug!("Accessory gave no panel geometry; video covers the display"),
    }

    let multi_codec = info
        .features
        .contains(AirPlayFeature::SUPPORTS_SCREEN_MULTI_CODEC);
    let hevc_expected = expects_hevc(info.hevc_info.is_some(), multi_codec, &info.source_version);
    tracing::info!(
        hevc_expected,
        hevc_info = info.hevc_info.is_some(),
        multi_codec,
        source_version = %info.source_version,
        "Accessory codec declaration"
    );

    Ok(AirPlayConnection {
        tx,
        width,
        height,
        max_fps,
        view,
        hevc_expected,
        tunnel_peer: None,
        now_playing: None,
        telephony: None,
        media_output: None,
    })
}

/// Where our stream sits on the accessory's panel, from `/info`'s `displayPanels`.
///
/// `None` when it covers the whole panel. An accessory that keeps a strip for its own instruments
/// gives an origin below the top, and a size that is what is left of the panel.
fn panel_view(
    info: &catplay_carplay::msg::InfoMessageResponse,
    display_uuid: &str,
) -> Option<VideoView> {
    let panel = info.display_panels.iter().find(|p| {
        p.initial_video_streams
            .iter()
            .any(|s| s.uuid == display_uuid)
    })?;
    let stream = panel
        .initial_video_streams
        .iter()
        .find(|s| s.uuid == display_uuid)?;
    let origin_x = stream.origin_x_pixels.unwrap_or(0);
    let origin_y = stream.origin_y_pixels.unwrap_or(0);
    if origin_x == 0 && origin_y == 0 {
        return None;
    }
    let width = panel.width_pixels?.saturating_sub(origin_x);
    let height = panel.height_pixels?.saturating_sub(origin_y);
    (width > 0 && height > 0).then_some(VideoView {
        origin_x: origin_x as f32,
        origin_y: origin_y as f32,
        width: width as f32,
        height: height as f32,
    })
}

// TEST 07: synthetic silence for diagnostic audio negotiation. No microphone or
// Android audio capture: test whether the accessory requires RTP alongside video.
pub(crate) struct BmwTestSilence {
    sink: Option<std::sync::Arc<std::sync::Mutex<AudioSinkBox<i16>>>>,
    worker: Option<tokio::task::JoinHandle<()>>,
    samples_per_tick: usize,
    ready: CancellationToken,
    stopped: CancellationToken,
}

impl BmwTestSilence {
    pub(crate) fn new(samples_per_tick: usize, ready: CancellationToken, stopped: CancellationToken) -> Self {
        Self { sink: None, worker: None, samples_per_tick, ready, stopped }
    }
}

impl AudioRecorder for BmwTestSilence {
    type Sample = i16;

    fn init(&mut self, sink: AudioSinkBox<i16>) -> RtspResult<()> {
        self.sink = Some(std::sync::Arc::new(std::sync::Mutex::new(sink)));
        Ok(())
    }

    fn start(&mut self) {
        self.stop(false);
        let Some(sink) = self.sink.clone() else { return };
        let silence = vec![0i16; self.samples_per_tick];
        let ready = self.ready.clone();
        let stopped = self.stopped.clone();
        self.worker = Some(tokio::spawn(async move {
            // SETUP may call start() before RECORD. No PCM enters the RTP
            // queue until both the RECORD response and first video enqueue.
            tokio::select! {
                biased;
                _ = stopped.cancelled() => return,
                _ = ready.cancelled() => {}
            }
            let mut tick = tokio::time::interval(Duration::from_millis(10));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    _ = stopped.cancelled() => break,
                    _ = tick.tick() => {}
                }
                let Ok(mut sink) = sink.lock() else { break };
                if stopped.is_cancelled() { break; }
                if sink.writable() >= silence.len() {
                    sink.write(&silence);
                }
            }
        }));
    }

    fn stop(&mut self, _drain: bool) {
        if let Some(worker) = self.worker.take() { worker.abort(); }
    }
}

impl Drop for BmwTestSilence {
    fn drop(&mut self) { self.stop(false); }
}

// TEST 08: negotiate AAC or PCM formats actually advertised for this stream.
// The sample count is interleaved PCM per 10ms, not the AAC access-unit size.
// Do not take over telephony or speech streams.
fn bmw_test_audio_choice(info: &InfoMessageResponse, stream: StreamType)
    -> Option<(AudioFormat, AudioType, usize)>
{
    for wanted in [AudioType::Default, AudioType::Media, AudioType::Compatibility] {
        for entry in &info.audio_formats {
            if entry.stream_type != stream || entry.audio_type.as_ref().is_some_and(|t| t != &wanted) {
                continue;
            }
            let Some(supported) = entry.audio_output_formats.as_ref() else { continue };
            for (format, samples) in [
                (AudioFormat::AAC_ELD_16000_MONO, 160usize),
                (AudioFormat::AAC_ELD_24000_MONO, 240),
                (AudioFormat::AAC_ELD_44100_STEREO, 882),
                (AudioFormat::AAC_LC_44100_STEREO, 882),
                (AudioFormat::PCM_48000_STEREO, 960),
                (AudioFormat::PCM_44100_STEREO, 882),
                (AudioFormat::PCM_48000_MONO, 480),
                (AudioFormat::PCM_44100_MONO, 441),
                (AudioFormat::PCM_24000_MONO, 240),
                (AudioFormat::PCM_16000_MONO, 160),
            ] {
                if supported.contains(format.clone()) {
                    return Some((format, wanted.clone(), samples));
                }
            }
        }
    }
    None
}

pub async fn run_video_stream(
    conn: AirPlayConnection,
    codec: VideoCodec,
    mut video_rx: mpsc::Receiver<EncodedFrame>,
    touch_tx: mpsc::Sender<TouchEvent>,
    key_tx: Option<mpsc::Sender<crate::hid::KeyEvent>>,
    keyframe_tx: mpsc::Sender<()>,
    handover: CancellationToken,
) -> Result<()> {
    let AirPlayConnection {
        tx,
        width,
        height,
        max_fps,
        view,
        hevc_expected: _,
        tunnel_peer,
        now_playing,
        telephony,
        media_output,
    } = conn;

    let legacy_bmw = tx.info_cached().manufacturer.eq_ignore_ascii_case("BMW")
        || tx.info_cached().model.to_ascii_lowercase().contains("nbtevo");
    tracing::info!(
        legacy_bmw,
        audio_formats = ?tx.info_cached().audio_formats,
        audio_latencies = ?tx.info_cached().audio_latencies,
        keepalive_stats = tx.info_cached().keep_alive_send_stats_as_body,
        "BMW TEST 07: negotiated capabilities"
    );

    // Claim the main screen BEFORE setting up the screen stream: without that ordering the head
    // unit does not consider us the screen owner, and tears the session down once video arrives.
    let mut modes = ResourceController::from_change_modes(&tx.info_cached().modes);
    let screen_before = modes.screen;
    if legacy_bmw {
        if let Some(next)=crate::bmw_resource_policy::initial_screen_candidate(&modes) { modes=next; }
        tracing::info!(?screen_before, after=?modes.screen, "BMW TEST 29: initial native screen ownership respected");
    } else if modes.screen.entity() != EntityEnum::Controller {
        let granted = modes.screen.take_by_controller(&Resource::take(
            ResourceID::MainScreen,
            ResourceTransferPriority::UserInitiated,
            ResourceConstraint::Anytime,
            ResourceConstraint::Anytime,
        ));
        tracing::info!(?screen_before, after=?modes.screen, granted, "BMW TEST 10: initial screen resource negotiation");
    }
    // TEST 09C: retain the accessory's main audio resource. The only diagnostic
    // audio stream allowed is AltAudio; do not claim the main audio resource.
    tracing::info!("BMW TEST 09C: main audio ownership unchanged");
    let initial_modes = modes.serialize_to_state();

    let (tunnel_stream, tunnel) = crate::iap2_tunnel::open(tx.clone());
    let tunnel_used = tunnel.when_used();
    let tunnel_ready = CancellationToken::new();
    let tunnel_ready_tx = tunnel_ready.clone();
    let mode_ack = CancellationToken::new();
    let metadata_allowed = CancellationToken::new();
    let metadata_gate = metadata_allowed.clone();
    let now_playing = if legacy_bmw { now_playing } else { None };
    let telephony = if legacy_bmw { telephony } else { None };
    let tunnel_peer = if legacy_bmw { tunnel_peer } else { None };
    let (mode_state_tx, mode_state_rx) = tokio::sync::watch::channel(initial_modes);
    // Only the specifically advertised BMW stereo format is eligible. No fallbacks.
    let media_output = media_output.filter(|_| legacy_bmw &&
        crate::bmw_audio_policy::legacy_media_supported(&tx.info_cached().audio_formats));
    let _media_session_stop = media_output.as_ref().map(|o| o.stop.clone().drop_guard());
    if let Some(output)=&media_output {
        output.bridge.set_resource_muted(!crate::bmw_resource_policy::media_allowed(&initial_modes));
    }
    let command_output = media_output.clone();
    let _tunnel_guard = abort_on_drop(tokio::spawn(async move {
        match crate::iap2_tunnel::start_session(tunnel_stream, tunnel_used).await {
            Ok(iap2) => crate::iap2_tunnel::run(iap2, tunnel_peer, tunnel_ready_tx, now_playing, metadata_gate, telephony).await,
            Err(e) => tracing::warn!(?e, "iAP2 tunnel session did not come up"),
        }
    }));

    let _cmd_guard = abort_on_drop(tokio::spawn(handle_accessory_commands(
        tx.clone(),
        modes,
        touch_tx,
        key_tx,
        keyframe_tx.clone(),
        tunnel,
        handover,
        mode_state_tx,
        command_output,
        legacy_bmw,
    )));

    // Reassert the latest negotiated state once, after the control session's
    // initial messages have been queued. Never overwrite the accessory's
    // resource constraints or assert a fictitious controller-owned screen.
    let mode_observer = mode_state_rx.clone();
    let mode_ack_worker = mode_ack.clone();
    let tunnel_observer = tunnel_ready.clone();
    let mode_tx = tx.clone();
    let _reassert_guard = abort_on_drop(tokio::spawn(async move {
        tunnel_ready.cancelled().await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let state = *mode_state_rx.borrow();
        tracing::info!(?state, "BMW TEST 10: reasserting negotiated modes after tunnel proof");
        match tokio::time::timeout(Duration::from_secs(2), mode_tx.assert_modes(state)).await {
            Ok(Ok(())) => {
                mode_ack_worker.cancel();
                tracing::info!("BMW TEST 10: mode reassertion accepted");
            },
            Ok(Err(err)) => tracing::warn!(?err, "BMW TEST 10: mode reassertion rejected"),
            Err(_) => tracing::warn!("BMW TEST 10: mode reassertion timed out"),
        }
    }));

    // Handle events before sending the initial mode assertion, in case the
    // accessory opens iAP2 or requests a mode change during this exchange.
    tx.assert_modes(initial_modes).await?;
    tracing::info!(?initial_modes, "BMW TEST 07: initial modes accepted");
    let latency = Duration::from_millis(100);

    // SETUP has to follow the modes assertion straight away - a head unit walks away if we stop
    // making progress.
    let mut screen_guard = tx.setup_screen(latency).await?;

    // Keep accepted audio guards alive until the video session ends.
    // An optional audio rejection must not make the video-only path fatal.
    let audio_ready = CancellationToken::new();
    let audio_stopped = CancellationToken::new();
    let _stop_audio_on_exit = audio_stopped.clone().drop_guard();
    let mut _audio_guard = None;
    if legacy_bmw {
        let stream = StreamType::AltAudio;
        if let Some((format, kind, samples)) = bmw_test_audio_choice(tx.info_cached(), stream) {
            tracing::info!(?stream, ?format, ?kind, "BMW TEST 09C: single audio SETUP");
            match tx.setup_audio(latency, stream, format, kind, None,
                Box::new(BmwTestSilence::new(samples, audio_ready.clone(), audio_stopped.clone()))).await {
                Ok(guard) => {
                    _audio_guard = Some(guard);
                    tracing::info!("BMW TEST 09C: single audio SETUP accepted");
                }
                Err(err) => {
                    audio_stopped.cancel();
                    return Err(eyre!("BMW TEST 09C: audio SETUP failed: {err}"));
                }
            }
        }
    }

    // Hold only RECORD, which is the promise that video is coming.
    let first_frame = wait_for_first_keyframe(&mut video_rx, &keyframe_tx).await?;

    let record_started = std::time::Instant::now();
    tx.record().await?;
    tracing::info!(elapsed = ?record_started.elapsed(), "RECORD sent, streaming video (BMW TEST 10)");
    let stream_started = std::time::Instant::now();
    // TEST22: preserve AltAudio for the entire automatically authorized media session.
    // The local bench verifies the sender, not BMW firmware compatibility.
    let media_trial = media_output.clone();
    let media_tx = tx.clone();
    // Keep AltAudio owned by the entire session, not by the media worker.
    let alt_was_open = _audio_guard.is_some();
    let _media_worker = abort_on_drop(tokio::spawn(async move {
        let Some(output) = media_trial else {
            std::future::pending::<()>().await;
            return;
        };
        let _stop = output.stop.clone().drop_guard();
        tokio::select! {
            biased;
            _ = output.stop.cancelled() => return,
            _ = output.granted.cancelled() => {}
        }
        if !output.fresh() { return; }
        if !alt_was_open {
            tracing::warn!("BMW TEST 22: no accepted AltAudio; stop without media SETUP");
            return;
        }
        tracing::info!("BMW TEST 22: retaining AltAudio during automatic one-shot MainHighAudio");
        if let Err(err) = crate::bmw_media_output::run(media_tx, output.clone()).await {
            tracing::warn!(?err, "BMW TEST 24: media worker failed; preserve control session if transport alive; no retry");
        } else {
            tracing::info!("BMW TEST 24: media worker stopped; no retry");
        }
    }));

    let mut sent_keyframe = false;
    // Set while a keyframe request is outstanding, so a sustained stall asks once rather than
    // once per frame (which would hold the encoder at an all-IDR stream and make things worse).
    let mut requested_keyframe = false;
    let mut dropped_full: u64 = 0;
    let mut frames_sent: u64 = 0;
    let mut video_readiness=crate::bmw_startup_policy::VideoReadiness::default();
    let mut first_video=false;
    let mut alt_gate_at: Option<std::time::Instant>=None;
    let mut last_heartbeat = std::time::Instant::now();
    let mut frames_at_last_heartbeat: u64 = 0;
    let mut last_audio_observation = std::time::Instant::now();
    if legacy_bmw {
        tracing::info!("BMW TEST 22: automatic MainHighAudio after stable video, fresh PCM and resource readiness");
    }
    const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);

    // The accessory honours our PTS (`respect_timestamps`), so an evenly-spaced timeline rather
    // than jittery arrival time is what makes playback smooth; `latency` soaks up the jitter.
    // Re-anchored to real time only if the clock drifts out of the safe window, so a PTS never
    // lands in the past (which the head unit rejects) or runs unboundedly ahead.
    let fps = if max_fps == 0 { 30 } else { max_fps };
    let frame_dur = Duration::from_nanos(1_000_000_000 / fps as u64);
    const AHEAD_LIMIT: Duration = Duration::from_millis(200);
    let mut next_pts: Option<std::time::Instant> = None;

    // The held keyframe goes out first, so the stream opens on it.
    let mut pending = Some(first_frame);
    let mut screen_hidden = false;
    let mut frames_received=0u64;let mut dropped_ownership=0u64;let mut dropped_stale=0u64;
    let mut waiting_resume_idr=false;
    let mut last_idr:Option<std::time::Instant>=None;
    let mut last_video_state_log=std::time::Instant::now();
    let mut watchdog=crate::bmw_watchdog::VideoWatchdog::default();
    loop {
        let encoded = match pending.take() {
            Some(frame) => frame,
            None => tokio::select! {
                biased;
                err = tx.closed() => {
                    audio_stopped.cancel();
                    return Err(eyre!("BMW TEST 09C: transmitter closed: {err:?}"));
                }
                next = video_rx.recv() => match next {
                    Some(frame) => frame,
                    None => break,
                }
            },
        };
        frames_received+=1;
        if screen_guard.is_closed() {
            audio_stopped.cancel();
            return Err(eyre!("BMW TEST 09C: screen closed"));
        }
        // Never enqueue new video while the accessory holds the display.
        // Leave the screen guard/keepalive alive; resume on an actual keyframe.
        let allowed = !legacy_bmw || crate::bmw_resource_policy::screen_allowed(&mode_observer.borrow());
        if legacy_bmw && watchdog.frame(std::time::Instant::now(),allowed) {
            // Recover only the video component; never take native resources
            // or restart AA/CarPlay on a watchdog observation.
            dropped_stale+=screen_guard.discard_pending_video() as u64;
            for _ in 0..64 {if video_rx.try_recv().is_ok(){dropped_stale+=1;}else{break;}}
            sent_keyframe=false;
            requested_keyframe=true;
            waiting_resume_idr=true;
            next_pts=None;
            video_readiness.invalidate();
            let _=keyframe_tx.try_send(());
            tracing::warn!(frames_received,frames_sent,dropped_ownership,dropped_full,
                "BMW TEST 29: watchdog visible encoder stall; requesting fresh IDR/config");
            continue;
        }
        if !allowed {
            dropped_ownership+=1;
            video_readiness.invalidate();
            if let Some(o)=&media_output{o.video_unready();}
            if !screen_hidden {
                tracing::info!("BMW TEST 24: screen yielded; retain CarPlay and audio");
                screen_hidden = true;
                dropped_stale+=screen_guard.discard_pending_video() as u64;
                sent_keyframe = false;
                requested_keyframe = false;
                next_pts = None;
            }
            if last_video_state_log.elapsed()>=Duration::from_secs(5) {
                tracing::info!(state=?*mode_observer.borrow(),frames_received,frames_sent,dropped_ownership,dropped_full,dropped_stale,
                    "BMW TEST 25: video RESOURCE_YIELDED; encoder active, waiting for explicit ownership return");
                last_video_state_log=std::time::Instant::now();
            }
            continue;
        }
        if screen_hidden {
            screen_hidden = false;
            sent_keyframe = false;
            requested_keyframe = true;
            waiting_resume_idr=true;
            next_pts=None;
            // Drop this pre-return frame and all queued encoder input.
            dropped_stale+=1+screen_guard.discard_pending_video() as u64;
            // Bound draining: a fast producer must not trap the receiver loop.
            for _ in 0..64 {if video_rx.try_recv().is_ok(){dropped_stale+=1;}else{break;}}
            let _ = keyframe_tx.try_send(());
            tracing::info!("BMW TEST 24: screen returned; request fresh keyframe");
            continue;
        }
        if waiting_resume_idr {
            // Android's keyframe request attaches SPS/PPS from its current
            // encoder generation. Do not restart on a stale bare IDR.
            if !encoded.keyframe || encoded.config.is_none() {
                dropped_stale+=1;
                if last_video_state_log.elapsed()>=Duration::from_secs(1) {
                    let _=keyframe_tx.try_send(());
                    tracing::info!("BMW TEST 25: WAITING_KEYFRAME with fresh SPS/PPS");
                    last_video_state_log=std::time::Instant::now();
                }
                continue;
            }
        }
        let data_len = encoded.data.len();
        let is_keyframe = encoded.keyframe;

        // Backpressure and catplay both re-arm this mid-stream; the stream has to (re)open on a
        // keyframe, so skip deltas until one arrives.
        if !sent_keyframe && !is_keyframe {
            continue;
        }

        // The accessory has stopped keeping up. `push_frame` would wait for a slot, turning the
        // backlog into latency, so drop the frame - and since every later delta references it,
        // ask for a keyframe so the picture recovers now rather than at the next natural IDR.
        if screen_guard.is_full() {
            video_readiness.invalidate();
            if let Some(o)=&media_output{o.video_unready();}
            dropped_full += 1;
            if !requested_keyframe {
                tracing::warn!(
                    queued = screen_guard.queue_len(),
                    "Accessory's screen queue is full; dropping frame and forcing a keyframe"
                );
                let _ = keyframe_tx.try_send(());
                requested_keyframe = true;
            }
            sent_keyframe = false;
            continue;
        }

        // Keep the smooth scheduled time while it stays in the safe window - strictly future, and
        // no more than AHEAD_LIMIT past the ideal - else re-anchor to `now + latency`.
        let now = std::time::Instant::now();
        let ideal = now + latency;
        // Use the actual monotonic capture cadence rather than scheduling
        // against the display's maximum frame rate in the BMW compatibility path.
        let pts_instant = if legacy_bmw {
            ideal
        } else {
            match next_pts {
                Some(t) if t > now && t <= ideal + AHEAD_LIMIT => t,
                _ => ideal,
            }
        };
        next_pts = Some(pts_instant + frame_dur);

        let frame = EncodedVideoFrame {
            pts: Pts(pts_instant),
            width,
            height,
            data: BytesMut::from(&encoded.data[..]),
            config: encoded.config.map(|avcc| AvccConfigExtended {
                hevc: codec.is_hevc(),
                avcc,
                video_latency: Duration::ZERO,
                width,
                height,
                respect_timestamps: true,
                view,
            }),
            nal_offsets: Some(encoded.nals),
            is_keyframe: Some(is_keyframe),
            header_buf: BytesMut::new(),
            chacha_tag_buf: BytesMut::new(),
        };

        let push_result = tokio::select! {
            biased;
            err = tx.closed() => {
                audio_stopped.cancel();
                return Err(eyre!("BMW TEST 09C: transmitter closed during video: {err:?}"));
            }
            result = screen_guard.push_frame(frame) => result,
        };
        if let Err((err, _)) = push_result {
            video_readiness.invalidate();
            if let Some(o)=&media_output{o.video_unready();}
            // A closed screen socket means the accessory tore the session down - bail so the
            // caller can restart the whole flow from a fresh Bluetooth connection.
            if matches!(err, ScreenTransmitError::Closed) {
                audio_stopped.cancel();
                tracing::warn!(elapsed = ?stream_started.elapsed(), frames_sent, dropped_full, "BMW TEST 09C: screen closed after RECORD");
                return Err(eyre!("Screen socket closed by accessory"));
            }
            if matches!(err, ScreenTransmitError::NeedsKeyframe) {
                // catplay refuses deltas until the stream has opened on a keyframe, and re-arms
                // that whenever the screen socket reconnects.
                if !requested_keyframe {
                    tracing::warn!("Screen stream needs a keyframe; requesting one");
                    let _ = keyframe_tx.try_send(());
                    requested_keyframe = true;
                }
                sent_keyframe = false;
                continue;
            }
            tracing::warn!("push_frame error: {err}");
        } else {
            frames_sent += 1;
            watchdog.submitted(std::time::Instant::now());
            if waiting_resume_idr {
                waiting_resume_idr=false;
                tracing::info!("BMW TEST 25: video STREAMING; fresh IDR and config queued");
            }
            if is_keyframe {last_idr=Some(std::time::Instant::now());}
            let now=std::time::Instant::now();
            video_readiness.success(now);
            if !first_video {
                first_video=true;
                tracing::info!(elapsed_ms=stream_started.elapsed().as_millis() as u64,
                    "BMW TEST 25: first video frame queued after RECORD ACK");
            }
            let stable=video_readiness.stable(now);
            if alt_was_open && !audio_ready.is_cancelled() && stable {
                audio_ready.cancel();
                alt_gate_at=Some(now);
                tracing::info!("BMW TEST 09C: video queued for at least 2s after RECORD; audio gate released");
            }
            // Metadata subscription does not gate media setup. Both depend on
            // actual tunnel/mode readiness and recent successful video.
            if legacy_bmw && !metadata_allowed.is_cancelled() && mode_ack.is_cancelled() &&
                tunnel_observer.is_cancelled() && stable {
                metadata_allowed.cancel();
                tracing::info!("BMW TEST 13B: metadata gate open after stable video and mode acknowledgment");
            }
            // Retain a short AltAudio settling interval, not a 30s trial timer.
            let alt_ready=alt_was_open && alt_gate_at.is_some_and(|t|t.elapsed()>=Duration::from_millis(300));
            if crate::bmw_startup_policy::ready(stable,alt_ready,tunnel_observer.is_cancelled(),mode_ack.is_cancelled()) {
                if let Some(output) = &media_output { output.video_ready(); }
            } else if let Some(output)=&media_output {output.video_unready();}
            sent_keyframe = true;
            requested_keyframe = false;
        }

        if legacy_bmw && last_audio_observation.elapsed() >= Duration::from_secs(5) {
            last_audio_observation = std::time::Instant::now();
            let state = *mode_observer.borrow();
            tracing::info!(
                elapsed_ms = stream_started.elapsed().as_millis() as u64,
                frames_received, frames_sent, dropped_ownership, dropped_stale, dropped_full,
                last_idr_age_ms=last_idr.map(|t|t.elapsed().as_millis() as u64),
                video_recently_stable=video_readiness.stable(std::time::Instant::now()),
                alt_settled=alt_gate_at.is_some_and(|t|t.elapsed()>=Duration::from_millis(300)),
                pcm_and_video_fresh=media_output.as_ref().is_some_and(|o|o.fresh()),
                tunnel_proof_queued = tunnel_observer.is_cancelled(),
                modes_reassertion_ack = mode_ack.is_cancelled(),
                alt_audio_open = alt_was_open && !audio_stopped.is_cancelled(),
                alt_audio_gate = audio_ready.is_cancelled(),
                ?state,
                "BMW TEST 12D: audio readiness snapshot (no new SETUP)"
            );
        }
        let elapsed = last_heartbeat.elapsed();
        if elapsed >= HEARTBEAT_INTERVAL {
            let sent = frames_sent - frames_at_last_heartbeat;
            let rate = sent as f64 / elapsed.as_secs_f64();
            tracing::info!(
                "Streaming heartbeat: {rate:.1} fps ({sent} frames / {:.1}s), last frame {data_len} bytes, target {fps} fps, {dropped_full} dropped to backpressure",
                elapsed.as_secs_f64()
            );
            last_heartbeat = std::time::Instant::now();
            frames_at_last_heartbeat = frames_sent;
        }
    }

    audio_stopped.cancel();
    tracing::info!("BMW TEST 24: session end reason=video source ended");
    Ok(())
}

/// How long to wait for the encoder's first keyframe before giving up on the session.
const FIRST_KEYFRAME_TIMEOUT: Duration = Duration::from_secs(10);

/// Block until the encoder has produced a keyframe.
///
/// RECORD starts the head unit's watchdog, so it must not be sent before there is a frame to send.
async fn wait_for_first_keyframe(
    video_rx: &mut mpsc::Receiver<EncodedFrame>,
    keyframe_tx: &mpsc::Sender<()>,
) -> Result<EncodedFrame> {
    // Anything already queued is stale. Dropping it can leave us mid-GOP, so ask for a fresh IDR.
    let mut dropped = 0;
    while video_rx.try_recv().is_ok() {
        dropped += 1;
    }
    if dropped > 0 {
        tracing::info!("Dropped {dropped} stale buffered frames; requesting a keyframe");
        let _ = keyframe_tx.try_send(());
    }

    // Warn while waiting: past a second it is the video source that has stalled, not the encoder.
    let started = std::time::Instant::now();
    let mut deltas = 0u32;
    let first = async {
        loop {
            let next = tokio::time::timeout(Duration::from_secs(1), video_rx.recv()).await;
            match next {
                Ok(Some(frame)) if frame.config.is_some() => {
                    tracing::info!(
                        "First keyframe after {:?} ({deltas} delta frames skipped)",
                        started.elapsed()
                    );
                    return Ok(frame);
                }
                Ok(Some(_)) => deltas += 1,
                Ok(None) => return Err(eyre!("encoder stopped before producing a keyframe")),
                Err(_) => tracing::warn!(
                    "Still waiting for the encoder's first keyframe after {:?} ({deltas} delta \
                     frames so far) - the accessory tears the session down ~2s from here",
                    started.elapsed()
                ),
            }
        }
    };

    match tokio::time::timeout(FIRST_KEYFRAME_TIMEOUT, first).await {
        Ok(frame) => frame,
        Err(_) => Err(eyre!(
            "no keyframe from the encoder within {:?}; not sending RECORD. The video source \
             produced nothing - check that the compositor is rendering (source=app) or that the \
             portal/PipeWire stream is live (source=desktop)",
            FIRST_KEYFRAME_TIMEOUT
        )),
    }
}

fn bmw17b_modes_valid(m: &ResourceController) -> bool {
    m.screen.entity() == EntityEnum::Controller && m.main_audio.entity() == EntityEnum::Controller
        && m.phone_call == EntityEnum::None && m.speech.entity == EntityEnum::None
        && m.turn_by_turn == EntityEnum::None
}
fn bmw17b_resource_candidate(current: &ResourceController) -> Option<ResourceController> {
    crate::bmw_resource_policy::initial_media_candidate(current)
}

/// Answer the CarPlay control commands the accessory sends over the AirPlay event channel. With no
/// real iPhone to proxy to, each command just needs acknowledging: ChangeModes gets a mode-state
/// response, everything else an OK. Touch arrives here too, as `HidSendReport` reports.
async fn handle_accessory_commands(
    tx: AirPlayTransmitterProxyRef,
    mut modes: ResourceController,
    touch_tx: mpsc::Sender<TouchEvent>,
    key_tx: Option<mpsc::Sender<crate::hid::KeyEvent>>,
    keyframe_tx: mpsc::Sender<()>,
    tunnel: crate::iap2_tunnel::Tunnel,
    handover: CancellationToken,
    mode_state_tx: tokio::sync::watch::Sender<catplay_carplay::modes::AirPlayModeState>,
    media_output: Option<std::sync::Arc<crate::bmw_media_output::Output>>,
    legacy_bmw: bool,
) {
    let mut touching = [false; 2];
    let mut voice_down = false;
    // The switchgear, by the uuid its reports carry; the touchscreen isn't among them.
    let mut switchgear = crate::hid::devices(
        tx.info_cached()
            .hid_devices
            .iter()
            .map(|d| (d.uuid.as_str(), d.name.as_str(), d.hid_descriptor.as_ref())),
    );
    // Every declared device, descriptor and all, so a control the parser skips can be worked out.
    for d in &tx.info_cached().hid_devices {
        tracing::info!(
            uuid = %d.uuid,
            name = %d.name,
            switchgear = switchgear.contains_key(&d.uuid),
            descriptor = %hex(d.hid_descriptor.as_ref()),
            "Accessory HID device"
        );
    }
    type ModePending=(std::pin::Pin<Box<catplay_carplay::rtsp_frame::RtspFuture>>,ResourceController);
    let mut pending: Option<ModePending> = None;
    // Separate acknowledgment for an explicit screen foreground request.
    type UiPending = (std::pin::Pin<Box<catplay_carplay::rtsp_frame::RtspFuture>>, ResourceController);
    let mut pending_ui: Option<UiPending> = None;
    let mut native_overlay=crate::bmw_resource_policy::NativeOverlay::default();
    let mut claimed = false;
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let mut cmd = tokio::select! {
            result = async { pending_ui.as_mut().expect("pending UI").0.as_mut().await }, if pending_ui.is_some() => {
                let (_, candidate) = pending_ui.take().expect("pending UI");
                match result {
                    Ok(resp) if resp.status == HttpStatus::Ok => {
                        modes=candidate;
                        mode_state_tx.send_replace(modes.serialize_to_state());
                        let _ = keyframe_tx.try_send(());
                        tracing::info!(cseq=?resp.cseq, "BMW TEST 24: explicit RequestUI modesChanged acknowledged");
                    }
                    result => {
                        // No intervening ChangeModes transaction (it clears the
                        // pending future). Do not show video on an uncertain grant.
                        // Candidate was never committed; current state stays unchanged.
                        mode_state_tx.send_replace(modes.serialize_to_state());
                        tracing::warn!(?result, "BMW TEST 24: RequestUI grant unconfirmed; screen remains yielded");
                    }
                }
                continue;
            }
            response = async { pending.as_mut().expect("pending modesChanged").0.as_mut().await }, if pending.is_some() => {
                let (_,candidate)=pending.take().expect("pending modesChanged");
                let output = media_output.as_ref().expect("media output");
                match response {
                    Ok(resp) if resp.status == HttpStatus::Ok => {
                        tracing::info!(cseq=?resp.cseq, "BMW TEST 17B: modesChanged RTSP OK");
                        if bmw17b_modes_valid(&candidate) && !output.stop.is_cancelled() {
                            modes=candidate;
                            output.bridge.set_resource_muted(!crate::bmw_resource_policy::media_allowed(&modes.serialize_to_state()));
                            mode_state_tx.send_replace(modes.serialize_to_state());
                            if output.fresh() {
                                output.granted.cancel();
                            } else {
                                // Ownership confirmed but PCM/video went stale before SETUP.
                                // Do not open 102 until fresh input returns.
                                output.release_unsubmitted_request();
                                claimed=false;
                                tracing::info!("BMW TEST 29: media grant confirmed; waiting for fresh PCM/video");
                            }
                        } else {
                            output.stop.cancel();
                        }
                    }
                    result => {
                        tracing::warn!(?result, "BMW TEST 17B: modesChanged not acknowledged");
                        output.stop.cancel();
                    }
                }
                continue;
            }
            _ = tick.tick(), if media_output.is_some() => {
                let output = media_output.as_ref().unwrap();
                // After activation, screen, speech and audio ownership are
                // independent. Do not cancel the session on a resource change.
                if claimed && !output.started.load(std::sync::atomic::Ordering::Acquire)
                    && pending.as_ref().is_some_and(|(_,candidate)|!bmw17b_modes_valid(candidate)) {
                    tracing::warn!("BMW TEST 24: resource changed during pending initial grant; cancel media only");
                    output.stop.cancel();
                }
                // Do not claim or consume the one attempt while the receiver's
                // current resource constraints prevent media ownership.
                if !claimed && pending_ui.is_none() && !native_overlay.blocks_ui() {
                    let Some(next) = bmw17b_resource_candidate(&modes) else { continue; };
                    if !output.take_auto_request() { continue; }
                    tracing::info!("BMW TEST 22: automatic media request accepted locally");
                    let state = next.serialize_to_state();
                    let command = Command::ModesChanged(catplay_carplay::msg::CommandModesChanged(state.serialize()));
                    match tx.send_command_noresp(&command, Duration::from_secs(2)) {
                        Ok(response) => {
                            claimed = true;
                            pending = Some((Box::pin(response),next));
                            tracing::info!(?state, "BMW TEST 17B: modesChanged queued");
                        }
                        Err(err) => {
                            tracing::warn!(?err, "BMW TEST 17B: mode request failed");
                            output.stop.cancel();
                            claimed = true;
                        }
                    }
                }
                continue;
            }
            cmd = tx.pop_command() => match cmd { Some(cmd) => cmd, None => break },
        };
        tracing::info!("BMW TEST 01: accessory command: {:?}", cmd.command().get_type());
        match cmd.command() {
            Command::ChangeModes(change) => {
                // A fresh receiver transaction supersedes the pending UI ACK.
                // Keep the latest actual arbitration state; never restore an
                // obsolete screen grant on a late response.
                let ui_was_pending = pending_ui.is_some();
                let before_controller=modes;
                let before = modes.serialize_to_state();
                let resp = if legacy_bmw { crate::bmw_resource_policy::change(&mut modes, change) }
                    else { modes.process_request_to_response(change) };
                let after = modes.serialize_to_state();
                if legacy_bmw {
                    native_overlay.observe(&before_controller,change,!resp.is_error());
                    if native_overlay.blocks_ui() {pending_ui.take();}
                    tracing::info!(native_overlay_pending=native_overlay.blocks_ui(),"BMW TEST 26: native overlay guard");
                }
                tracing::info!(?before, ?change, ?after, ?resp, "BMW TEST 10: ChangeModes transaction");
                if !resp.is_error() && pending.is_some() {
                    // An accepted receiver transaction supersedes the pending local
                    // claim before the SETUP worker has been released.
                    pending.take();
                    if let Some(output)=&media_output{output.release_unsubmitted_request();}
                    claimed=false;
                    tracing::warn!("BMW TEST 25: ChangeModes supersedes pending initial media grant");
                    tracing::info!("BMW TEST 29: pre-SETUP media activation rearmed after authoritative resource change");
                }
                if let Some(output) = &media_output {
                    // Only valid transactions affect ownership. Flush old PCM
                    // when native speech/calls or a native audio owner intervenes.
                    let was_allowed=crate::bmw_resource_policy::media_allowed(&before);
                    let allowed=crate::bmw_resource_policy::media_allowed(&after);
                    output.bridge.set_resource_muted(!allowed);
                    if was_allowed!=allowed {
                        output.flush();
                        tracing::info!(allowed,"BMW TEST 29: MainAudio resource transition; stale PCM cleared");
                    }
                    // If the single SETUP has already been released, keep the old
                    // conservative stop on a conflicting pre-start resource change.
                    if output.granted.is_cancelled() && !output.started.load(std::sync::atomic::Ordering::Acquire)
                        && !bmw17b_modes_valid(&modes) {
                        output.stop.cancel();
                    }
                }
                if !resp.is_error() {
                    if ui_was_pending {
                        pending_ui.take();
                        tracing::info!("BMW TEST 24: ChangeModes supersedes pending RequestUI");
                    }
                    mode_state_tx.send_replace(after);
                }
                if cmd.respond_plist(HttpStatus::Ok, resp).is_err() {
                    tracing::warn!("BMW TEST 24: ChangeModes response serialization failed");
                    cmd.respond_err();
                }
            }
            Command::RequestUI(ui) if legacy_bmw => {
                let url=ui.url.as_deref();
                let foreground=crate::bmw_resource_policy::foreground_url(url);
                // Only known-safe fixed values are logged. Never dump a URL
                // path/query, which could contain private app or location data.
                let url_kind=match url {
                    None=>"absent",Some("")=>"empty",Some("nowplaying:")=>"nowplaying:",
                    Some("nowmusic:")=>"nowmusic:",Some("carplay:")=>"carplay:",
                    Some(_)=>"other_nonempty",
                };
                let (scheme,protocol_only)=crate::bmw_resource_policy::diagnostic_url(url);
                tracing::info!(?scheme,?protocol_only,url_bytes=url.map(str::len),"BMW TEST 29: RequestUI scheme diagnostics");
                tracing::info!(url_kind,url_bytes=url.map(str::len),foreground,pending_ui=pending_ui.is_some(),
                    native_overlay_pending=native_overlay.blocks_ui(),state=?modes.serialize_to_state(),"BMW TEST 26: RequestUI RX");
                if !foreground {
                    tracing::info!("BMW TEST 26: nonempty RequestUI URL unsupported");
                    cmd.respond_status(HttpStatus::NotImplemented);
                    continue;
                }
                if native_overlay.blocks_ui() || pending_ui.is_some() || pending.is_some() {
                    cmd.respond_status(HttpStatus::Conflict);
                    continue;
                }
                let Some(next)=crate::bmw_resource_policy::request_ui(&modes) else {
                    tracing::info!("BMW TEST 24: RequestUI blocked by native resource constraints");
                    cmd.respond_status(HttpStatus::Conflict);
                    continue;
                };
                if modes==next {
                    cmd.respond_ok();
                    let _=keyframe_tx.try_send(());
                    continue;
                }
                let state=next.serialize_to_state();
                let command=Command::ModesChanged(catplay_carplay::msg::CommandModesChanged(state.serialize()));
                match tx.send_command_noresp(&command,Duration::from_secs(2)) {
                    Ok(response) => {
                        pending_ui=Some((Box::pin(response),next));
                        tracing::info!(?state, "BMW TEST 24: explicit RequestUI modesChanged queued");
                        cmd.respond_ok();
                    }
                    Err(err) => {
                        tracing::warn!(?err, "BMW TEST 24: RequestUI modesChanged queue failed");
                        cmd.respond_err();
                    }
                }
            }
            Command::ForceKeyFrame(_) => {
                // Asked for when the accessory has lost sync: it has just joined the stream, or
                // dropped enough packets that its decoder can no longer follow the deltas.
                tracing::debug!("Accessory requested a keyframe");
                let _ = keyframe_tx.try_send(());
                cmd.respond_ok();
            }
            Command::HidSendReport(r) if switchgear.contains_key(&r.uuid) => {
                let report = r.hid_report.as_ref();
                let device = switchgear.get_mut(&r.uuid).expect("checked above");
                let keys = device.decode(report);
                tracing::info!(name = %device.name, report = ?report, ?keys, "Switchgear");
                if let Some(key_tx) = &key_tx {
                    for key in keys {
                        let _ = key_tx.try_send(key);
                    }
                }
                cmd.respond_ok();
            }
            Command::HidSendReport(r) => {
                if legacy_bmw && !crate::bmw_resource_policy::screen_allowed(&mode_state_tx.borrow()) {
                    // No touch routing to a hidden CarPlay view.
                    touching = [false; 2];
                    cmd.respond_ok();
                    continue;
                }
                let report = r.hid_report.as_ref();
                let events = parse_touch_report(report, &mut touching);
                for event in &events {
                    // The touchscreen's logical maximum is the whole panel, which is also the
                    // compositor's coordinate space, so reports pass through unshifted - the app
                    // sits at the view's origin there and picks up only what lands on it.
                    // The only view onto what the accessory reports at the screen edges, where the
                    // Android system gestures live - see `RUST_LOG=libslipstream::airplay=debug`.
                    tracing::debug!(
                        "touch {:?} slot={} panel=({},{}) report={report:02x?}",
                        event.event_type,
                        event.slot,
                        event.x,
                        event.y,
                    );
                    if touch_tx.try_send(event.clone()).is_err() {
                        // A dropped Down loses the whole gesture: the compositor latches focus at
                        // Down, so the motions that follow land nowhere.
                        tracing::warn!("touch queue full, dropped a report");
                    }
                }
                if events.is_empty() && matches!(report.len(), 5 | 12) {
                    // A no-contact report while no contact is held: normal between gestures, but
                    // it is also what a missed Down looks like, so keep it visible at trace level.
                    tracing::trace!("touch idle report={report:02x?}");
                } else if events.is_empty() {
                    // Not a touch shape: a control the switchgear parser didn't take.
                    tracing::info!(uuid = %r.uuid, report = %hex(report), "Unrecognised HID report");
                }
                cmd.respond_ok();
            }
            Command::DisableBluetooth(_) => {
                // Accessories seen so far drop the channel themselves, so this only marks the
                // handover. One that sends it and then waits for us to disconnect would hang.
                tracing::info!("Accessory asked us to disable Bluetooth");
                cmd.respond_ok();
                handover.cancel();
            }
            Command::IApSendMessage(m) => {
                // iAP2 continues here once the accessory drops the Bluetooth link - see
                // `iap2_tunnel`. Answer first: catplay blocks its event server on our response.
                let data = m.data.as_ref().to_vec();
                cmd.respond_ok();
                tunnel.deliver(data);
                continue;
            }
            Command::RequestSiri(siri) if legacy_bmw => {
                // A native speech appState is not a request to fake Siri.
                // No microphone, assistant session, or recognition result is implemented.
                tracing::info!(action=?siri.siri_action, "BMW TEST 24: RequestSiri unsupported; RTSP 501");
                cmd.respond_status(HttpStatus::NotImplemented);
            }
            Command::RequestSiri(siri) => {
                // The CFMOTO sends only prewarm at the press and up at the release: prewarm is the
                // press, and a down after it isn't another.
                let down = !matches!(siri.siri_action, SiriAction::ButtonUp);
                tracing::info!(action = ?siri.siri_action, "Accessory voice button");
                if down != voice_down {
                    voice_down = down;
                    if let Some(key_tx) = &key_tx {
                        let _ = key_tx.try_send(crate::hid::voice_assist(down));
                    }
                }
                cmd.respond_ok();
            }
            _ => cmd.respond_ok(),
        }
    }
    tracing::debug!("Accessory command handler ended");
}

/// A single-finger CarPlay touchscreen HID report: 5 bytes - a status byte (bit 0 = tip switch,
/// the rest padding), then X/Y as little-endian u16 in display pixels.
#[derive(DekuRead, Debug, Clone, Copy, PartialEq)]
#[deku(endian = "little")]
struct ShortTouchReport {
    status: u8,
    x: u16,
    y: u16,
}

/// One finger of a 12-byte report: its transducer index (`0x38`), then the tip switch (bit 0) and
/// X/Y as little-endian u16, per the touchscreen's HID descriptor.
#[derive(DekuRead, Debug, Clone, Copy, PartialEq)]
#[deku(endian = "little")]
struct Contact {
    _index: u8,
    status: u8,
    x: u16,
    y: u16,
}

/// The two-finger shape: 12 bytes, a contact per 6. Each contact's position in the report is its
/// slot.
#[derive(DekuRead, Debug, Clone, Copy, PartialEq)]
struct LongTouchReport {
    contacts: [Contact; 2],
}

/// Decode a CarPlay touchscreen HID report into an event per contact that changed. Both shapes
/// are seen in the wild, keyed here on length since that alone disambiguates them; a report
/// matching neither is ignored. The compositor renders at the accessory's resolution, so
/// coordinates pass through unscaled. `touching` tracks each slot across reports, to emit
/// Down/Motion/Up.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_touch_report(bytes: &[u8], touching: &mut [bool; 2]) -> Vec<TouchEvent> {
    let contacts: Vec<(u8, u16, u16)> = match bytes.len() {
        5 => match ShortTouchReport::from_bytes((bytes, 0)) {
            Ok((_, r)) => vec![(r.status, r.x, r.y)],
            Err(_) => return Vec::new(),
        },
        12 => match LongTouchReport::from_bytes((bytes, 0)) {
            Ok((_, r)) => r.contacts.iter().map(|c| (c.status, c.x, c.y)).collect(),
            Err(_) => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    let mut events = Vec::new();
    for (slot, (status, x, y)) in contacts.into_iter().enumerate() {
        let tip = status & 1 != 0;
        let event_type = match (touching[slot], tip) {
            (false, true) => TouchEventType::Down,
            (true, true) => TouchEventType::Motion,
            (true, false) => TouchEventType::Up,
            (false, false) => continue,
        };
        touching[slot] = tip;
        events.push(TouchEvent {
            event_type,
            slot: slot as u32,
            x: x as f64,
            y: y as f64,
        });
    }
    events
}

/// Abort a spawned task when the guard is dropped.
fn abort_on_drop(handle: tokio::task::JoinHandle<()>) -> impl Drop {
    struct Guard(tokio::task::JoinHandle<()>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    Guard(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bmw_test09_audio_gate_and_stop() {
        use catplay_carplay::audio::AudioSink;
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        struct CountingSink(Arc<AtomicUsize>);
        impl AudioSink for CountingSink {
            type Sample = i16;
            fn writable(&mut self) -> usize { 8192 }
            fn write(&mut self, pcm: &[i16]) {
                assert!(pcm.iter().all(|&s| s == 0));
                self.0.fetch_add(pcm.len(), Ordering::SeqCst);
            }
        }
        let count = Arc::new(AtomicUsize::new(0));
        let ready = CancellationToken::new();
        let stopped = CancellationToken::new();
        let mut rec = BmwTestSilence::new(160, ready.clone(), stopped.clone());
        rec.init(Box::new(CountingSink(count.clone()))).unwrap();
        rec.start();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(count.load(Ordering::SeqCst), 0, "PCM leaked before RECORD gate");
        ready.cancel();
        tokio::time::timeout(Duration::from_secs(2), async {
            while count.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.expect("PCM after gate");
        stopped.cancel();
        // Await the worker itself: prove that cancellation ends the producer.
        tokio::time::timeout(Duration::from_secs(2), rec.worker.take().unwrap())
            .await.expect("worker stopped").expect("worker did not panic");
        let last = count.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(count.load(Ordering::SeqCst), last);
        eprintln!("BMW TEST 09 gate: zero samples before ready; worker stopped");

        // A failed session that never reached RECORD must never emit PCM.
        let count = Arc::new(AtomicUsize::new(0));
        let stopped = CancellationToken::new();
        let mut rec = BmwTestSilence::new(160, CancellationToken::new(), stopped.clone());
        rec.init(Box::new(CountingSink(count.clone()))).unwrap();
        rec.start();
        stopped.cancel();
        tokio::time::timeout(Duration::from_secs(2), rec.worker.take().unwrap())
            .await.expect("pre-RECORD cancellation").unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn bmw_test09b_control_packets() {
        use catplay_carplay::rtp::{bmw_decode_control as parse, BmwControlPacket as P};
        // AirPlay example layout: 8-byte header, NTP, next RTP.
        let mut sync = [0u8;20];
        sync[..4].copy_from_slice(&[0x80,0xd4,0,4]);
        sync[4..8].copy_from_slice(&480u32.to_be_bytes());
        sync[8..16].copy_from_slice(&0x12345678abcdef00u64.to_be_bytes());
        sync[16..20].copy_from_slice(&960u32.to_be_bytes());
        assert_eq!(parse(&sync), Some(P::AirplaySync {
            rtp:480, ntp:0x12345678abcdef00, next_rtp:960,
        }));
        let mut timing = [0u8;32];
        timing[..4].copy_from_slice(&[0x80,0xd2,0,7]);
        timing[24..32].copy_from_slice(&42u64.to_be_bytes());
        assert_eq!(parse(&timing), Some(P::AirplayTiming {
            response:false, origin:0, receive:0, transmit:42,
        }));
        timing[1] = 0xd3;
        assert!(matches!(parse(&timing), Some(P::AirplayTiming { response:true, .. })));
        let resend = [0x80,0xd5,0,2,0,0,0,0,0,9,0,3];
        assert_eq!(parse(&resend), Some(P::AirplayRetransmit { first:9, count:3 }));
        let mut reply = [0u8;16];
        reply[..4].copy_from_slice(&[0x80,0xd6,0,1]);
        assert_eq!(parse(&reply), Some(P::AirplayRetransmitReply { bytes:16 }));

        // Standard RTCP sender report (no reception blocks).
        let mut sr = [0u8;28];
        sr[..4].copy_from_slice(&[0x80,200,0,6]);
        sr[4..8].copy_from_slice(&7u32.to_be_bytes());
        sr[8..16].copy_from_slice(&42u64.to_be_bytes());
        sr[16..20].copy_from_slice(&480u32.to_be_bytes());
        sr[20..24].copy_from_slice(&1u32.to_be_bytes());
        sr[24..28].copy_from_slice(&60u32.to_be_bytes());
        assert_eq!(parse(&sr), Some(P::RtcpSenderReport {
            ssrc:7, ntp:42, rtp:480, packets:1, octets:60,
        }));
        let rr = [0x80,201,0,1,0,0,0,7];
        assert_eq!(parse(&rr), Some(P::RtcpReceiverReport { ssrc:7, reports:0, first_fraction_lost:None, first_extended_sequence:None, first_jitter:None }));
        for packet in [&sync[..], &timing[..], &resend[..], &reply[..], &sr[..], &rr[..]] {
            for n in 0..packet.len() {
                assert_eq!(parse(&packet[..n]), None, "truncated control packet: {n}");
            }
        }
        let mut invalid = sr;
        invalid[0] = 0x81; // advertises a missing report block
        assert_eq!(parse(&invalid), None);
        invalid[0] = 0x80;
        invalid[2] = 0xff; // impossible length
        assert_eq!(parse(&invalid), None);
        assert!(matches!(parse(&[0x80,222,0,0]), Some(P::Unknown { .. })));
        eprintln!("BMW TEST 09B audio control parser: valid, truncated and malformed cases passed");
    }

    #[test]
    fn bmw_test09b_clock_mapping() {
        use catplay_carplay::clock::NtpU64;
        // A 480-sample AAC-ELD frame has different durations at different rates.
        // Derive elapsed time from total sample count, not rounded frame duration.
        for (rate, frame) in [(16000u64,480u64),(24000,480),(44100,480),(44100,1024)] {
            let origin = 0xffff_ff00u32;
            for packets in [0u64, 1, 100, 10000] {
                let samples = packets*frame;
                let stamp = origin.wrapping_add(samples as u32);
                assert_eq!(stamp.wrapping_sub(origin) as u64, samples);
                let nanos = i128::from(samples)*1_000_000_000/i128::from(rate);
                let ntp = NtpU64::from_monotonic_nanos(nanos);
                assert!((ntp.as_nanos()-nanos).abs() <= 1);
            }
        }
        eprintln!("BMW TEST 09B sample-clock mapping and RTP wraparound passed");
    }

    #[test]
    fn bmw_test09_rtp_aac_roundtrip() {
        use catplay_carplay::audio::{AudioStreamBasicDescription as Asbd, AudioSink,
            codec::{AudioEncoderFactory, AudioDecoder, AudioDecoderFactory,
                runtime::{AudioEncoderDispatch, AudioDecoderDispatch}}};
        use catplay_carplay::rtp::{AsRtpPacket, RtpCipher, RtpAesCbcDecoder,
            RtpChaChaDecoder, RTP_PACKET_MAX, RTP_HEADER_SIZE, record::{RtpRecorder, RtpSink}};
        use std::num::NonZeroUsize;

        // Test actual recorder serialization, not a separately invented packet.
        for (rate, channels, eld, stream) in [
            (16000u32, 1u32, true, StreamType::MainAudio),
            (24000, 1, true, StreamType::MainAudio),
            (44100, 2, true, StreamType::AltAudio),
            (44100, 2, false, StreamType::MainHighAudio),
        ] {
            for mode in 0..3 {
                // Synthetic keys exclusively for offline tests, no network socket.
                let (tx, mut rx) = match mode {
                    0 => (RtpCipher::None, RtpCipher::None),
                    1 => (RtpCipher::AesCbc(RtpAesCbcDecoder::new(&[1;16], &[2;16])),
                          RtpCipher::AesCbc(RtpAesCbcDecoder::new(&[1;16], &[2;16]))),
                    _ => (RtpCipher::ChaCha(RtpChaChaDecoder::new([3;32], 42, false)),
                          RtpCipher::ChaCha(RtpChaChaDecoder::new([3;32], 42, true))),
                };
                let output = if eld { Asbd::fill_aac_eld(rate, channels) }
                    else { Asbd::fill_aac_lc(rate, channels) };
                let input = Asbd::fill_pcm(rate, 16, 16, channels as u8, false);
                let enc = AudioEncoderDispatch::new(input, output).expect("encoder");
                let mut dec = AudioDecoderDispatch::new(output).expect("decoder");
                let samples = NonZeroUsize::new((output.frames_per_packet * channels) as usize).unwrap();
                let (mut recorder, ring) = RtpRecorder::new(enc, stream, samples,
                    NonZeroUsize::new(channels as usize).unwrap(), tx);
                let mut sink = RtpSink::new(ring, samples, || {});
                let pcm = vec![0i16; samples.get()];
                let mut decoded = vec![0i16; samples.get()*2];
                let mut packets = Vec::new();
                for _ in 0..32 {
                    sink.write(&pcm);
                    recorder.drain(|batch| {
                        packets.extend(batch.iter().map(|p| p.to_vec()));
                    }).expect("RTP packet generation");
                }
                assert_eq!(packets.len(), 32);
                for (i, packet) in packets.iter_mut().enumerate() {
                    assert!(packet.len() > RTP_HEADER_SIZE && packet.len() <= RTP_PACKET_MAX);
                    let p = rx.decode(packet).expect("RTP decrypt/parse");
                    let h = p.header();
                    assert_eq!(h.version, 2);
                    assert_eq!(h.payload_type, stream as u8);
                    assert_eq!(h.sequence_number, i as u16);
                    assert_eq!(h.timestamp, i as u32 * output.frames_per_packet);
                    let (n, _) = dec.decode(p.payload(), &mut decoded).expect("AAC payload decode");
                    assert!(n > 0 && n <= decoded.len());
                }
                eprintln!("BMW TEST 09 RTP local roundtrip passed {rate} Hz {channels}ch ELD={eld} cipher={mode}");
            }
        }
    }


    // Run before building the APK: verify the exact four formats announced
    // by the BMW, including RAW AAC-ELD with a 480-sample frame.
    #[test]
    fn bmw_test_aac_codec() {
        use catplay_carplay::audio::{AudioStreamBasicDescription as Asbd,
            codec::{AudioEncoder, AudioEncoderFactory, AudioDecoder, AudioDecoderFactory,
                runtime::{AudioEncoderDispatch, AudioDecoderDispatch}}};
        for (rate, channels, eld) in [
            (16000u32, 1u32, true), (24000, 1, true),
            (44100, 2, true), (44100, 2, false)
        ] {
            let output = if eld { Asbd::fill_aac_eld(rate, channels) }
                else { Asbd::fill_aac_lc(rate, channels) };
            let input = Asbd::fill_pcm(rate, 16, 16, channels as u8, false);
            let mut enc = AudioEncoderDispatch::new(input, output)
                .unwrap_or_else(|e| panic!("AAC encoder {rate}Hz {channels}ch ELD={eld}: {e:?}"));
            let mut dec = AudioDecoderDispatch::new(output).expect("AAC decoder");
            let pcm = vec![0i16; (output.frames_per_packet * channels) as usize];
            let mut coded = vec![0u8; 8192];
            let mut decoded = vec![0i16; pcm.len() * 2];
            for _ in 0..8 {
                let (written, consumed) = enc.encode(&pcm, &mut coded).expect("AAC encode");
                assert_eq!(consumed, pcm.len(), "PCM consumption");
                assert!(written > 0 && written <= coded.len(), "AAC access unit");
                let (samples, _) = dec.decode(&coded[..written], &mut decoded).expect("AAC decode");
                assert!(samples > 0 && samples <= decoded.len(), "decoded sample count");
            }
            eprintln!("BMW TEST 08 AAC smoke test passed {rate} Hz {channels} ch ELD={eld}");
        }
    }


    /// Two accessories captured from a real iPhone: neither declares a codec, and only the
    /// implementation version separates the one that gets HEVC from the one that gets H264.
    #[test]
    fn hevc_follows_the_accessory_not_the_default() {
        assert!(expects_hevc(false, false, "475.8.2"));
        assert!(!expects_hevc(false, false, "320.14"));

        // A declaration settles it whatever the version says, and an unparseable version is not
        // evidence of anything.
        assert!(expects_hevc(true, false, "320.14"));
        assert!(expects_hevc(false, true, "320.14"));
        assert!(!expects_hevc(false, false, ""));
    }

    fn delta() -> EncodedFrame {
        EncodedFrame {
            data: vec![0u8; 4],
            nals: Vec::new(),
            keyframe: false,
            config: None,
        }
    }

    fn keyframe() -> EncodedFrame {
        EncodedFrame {
            data: vec![1u8; 8],
            nals: Vec::new(),
            keyframe: true,
            config: Some(AvccConfig {
                nal_size_len: 4,
                sps_pps: vec![0x67, 0x42, 0x68, 0xce],
            }),
        }
    }

    /// RECORD must not go out on a delta frame - the accessory's stream has to open on a keyframe.
    #[tokio::test]
    async fn first_keyframe_skips_deltas() {
        let (tx, mut rx) = mpsc::channel(8);
        let (kf_tx, _kf_rx) = mpsc::channel(1);
        // Produced after the wait begins: a cold pipeline emitting into an already-drained channel.
        let producer = tokio::spawn(async move {
            for _ in 0..3 {
                tx.send(delta()).await.unwrap();
            }
            tx.send(keyframe()).await.unwrap();
        });

        let frame = wait_for_first_keyframe(&mut rx, &kf_tx)
            .await
            .expect("keyframe");
        assert!(frame.config.is_some());
        assert_eq!(frame.data.len(), 8);
        producer.await.unwrap();
    }

    /// Frames already queued predate the session. They get dropped, and because dropping can
    /// land us mid-GOP we ask for a fresh IDR rather than waiting out the keyframe interval.
    #[tokio::test]
    async fn stale_frames_dropped_and_keyframe_requested() {
        let (tx, mut rx) = mpsc::channel(8);
        let (kf_tx, mut kf_rx) = mpsc::channel(1);
        // Queued before the wait starts, so `try_recv` sees them: a stale keyframe among them must
        // still be discarded rather than opening the stream on old content.
        tx.send(keyframe()).await.unwrap();
        tx.send(delta()).await.unwrap();

        let fresh = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            tx.send(keyframe()).await.unwrap();
        });

        let frame = wait_for_first_keyframe(&mut rx, &kf_tx)
            .await
            .expect("keyframe");
        assert!(frame.config.is_some());
        assert!(
            kf_rx.try_recv().is_ok(),
            "a keyframe should have been requested"
        );
        fresh.await.unwrap();
    }

    /// A dead encoder has to surface as an error rather than hanging: the caller aborts the
    /// session instead of leaving an AirPlay connection open that will never carry video.
    #[tokio::test]
    async fn encoder_closing_without_a_keyframe_errors() {
        let (tx, mut rx) = mpsc::channel(8);
        let (kf_tx, _kf_rx) = mpsc::channel(1);
        tx.send(delta()).await.unwrap();
        drop(tx);

        assert!(wait_for_first_keyframe(&mut rx, &kf_tx).await.is_err());
    }

    // Real 5-byte reports: the parser must turn a stream of them into a well-formed
    // Down -> Motion* -> Up gesture with the right coordinates.
    /// The one event a report must produce, as (type, slot, x, y).
    fn only(events: Vec<TouchEvent>) -> (TouchEventType, u32, f64, f64) {
        assert_eq!(events.len(), 1, "{events:?}");
        let e = &events[0];
        (e.event_type, e.slot, e.x, e.y)
    }

    #[test]
    fn touch_report_gesture() {
        let mut touching = [false; 2];

        // First contact -> Down at (0x01c7, 0x02eb) = (455, 747).
        let down = parse_touch_report(&[0x01, 0xc7, 0x01, 0xeb, 0x02], &mut touching);
        assert_eq!(only(down), (TouchEventType::Down, 0, 455.0, 747.0));

        // Still touching, moved -> Motion at (0x0147, 0x02fb) = (327, 763).
        let mv = parse_touch_report(&[0x01, 0x47, 0x01, 0xfb, 0x02], &mut touching);
        assert_eq!(only(mv), (TouchEventType::Motion, 0, 327.0, 763.0));

        // tip=0 -> Up (a real lift-off report).
        let up = parse_touch_report(&[0x00, 0x00, 0x00, 0x32, 0x03], &mut touching);
        assert_eq!(only(up).0, TouchEventType::Up);
        assert_eq!(touching, [false; 2]);

        // No contact while not touching, and non-touch reports -> ignored.
        assert!(parse_touch_report(&[0, 0, 0, 0, 0], &mut touching).is_empty());
        assert!(parse_touch_report(&[0x01], &mut touching).is_empty());
    }

    // Other accessories report the same touch in a 12-byte shape, with a second contact behind
    // the first; both shapes must parse without one clobbering the other.
    #[test]
    fn touch_report_gesture_long_format() {
        let mut touching = [false; 2];

        // Down at (0x0104, 0x0172) = (260, 370).
        let down = parse_touch_report(
            &[0x00, 0x01, 0x04, 0x01, 0x72, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00],
            &mut touching,
        );
        assert_eq!(only(down), (TouchEventType::Down, 0, 260.0, 370.0));

        // Still touching, moved -> Motion at (0x010b, 0x016b) = (267, 363).
        let mv = parse_touch_report(
            &[0x00, 0x01, 0x0b, 0x01, 0x6b, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00],
            &mut touching,
        );
        assert_eq!(only(mv), (TouchEventType::Motion, 0, 267.0, 363.0));

        // tip=0 -> Up at (0x0074, 0x0156) = (116, 342).
        let up = parse_touch_report(
            &[0x00, 0x00, 0x74, 0x00, 0x56, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00],
            &mut touching,
        );
        assert_eq!(only(up), (TouchEventType::Up, 0, 116.0, 342.0));
    }

    // Two fingers on the bench AUTO BOX: the second lands, the first lifts while the second is
    // still down, then the second lifts - each finger keeps its own slot throughout.
    #[test]
    fn touch_report_two_fingers() {
        let mut touching = [false; 2];

        let first = parse_touch_report(
            &[0x00, 0x01, 0x08, 0x01, 0x5a, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00],
            &mut touching,
        );
        assert_eq!(only(first), (TouchEventType::Down, 0, 264.0, 90.0));

        // (0x037b, 0x00e2) = (891, 226) joins; the first holds still and reports a Motion.
        let both = parse_touch_report(
            &[0x00, 0x01, 0x08, 0x01, 0x5a, 0x00, 0x01, 0x01, 0x7b, 0x03, 0xe2, 0x00],
            &mut touching,
        );
        let both: Vec<_> = both.iter().map(|e| (e.event_type, e.slot)).collect();
        assert_eq!(both, [(TouchEventType::Motion, 0), (TouchEventType::Down, 1)]);

        let first_up = parse_touch_report(
            &[0x00, 0x00, 0x08, 0x01, 0x5a, 0x00, 0x01, 0x01, 0x7b, 0x03, 0xe2, 0x00],
            &mut touching,
        );
        let first_up: Vec<_> = first_up.iter().map(|e| (e.event_type, e.slot)).collect();
        assert_eq!(first_up, [(TouchEventType::Up, 0), (TouchEventType::Motion, 1)]);

        let second_up = parse_touch_report(
            &[0x00, 0x00, 0x08, 0x01, 0x5a, 0x00, 0x01, 0x00, 0x7b, 0x03, 0xe2, 0x00],
            &mut touching,
        );
        assert_eq!(only(second_up), (TouchEventType::Up, 1, 891.0, 226.0));
        assert_eq!(touching, [false; 2]);
    }
}
