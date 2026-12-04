//! TEST 12 — offline-only state machine for late media negotiation.
//! Compiled ONLY by host tests. No car connection, no APK, no hardware I/O.
//! Based on TEST 11's captured MainHighAudio capabilities and the staged
//! sequence documented by DroidCar. The timing thresholds below are lab
//! policy, not documented BMW or Apple protocol requirements.

use catplay_carplay::msg::{AudioFormat, AudioType, StreamDescriptionAudio, StreamType};
use std::time::Duration;

const STABLE_MS: u64 = 12_000;
const RECENT_MS: u64 = 2_000;
const RESPONSE_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Screen, Record1, Video, Resource, AltTeardown, AudioSetup, Record2, Media, Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    None, Record1, RequestResource, TeardownAlt, SetupMedia, Record2, EnableRtp, Stop,
}

#[derive(Clone, Copy, Debug)]
enum Event {
    ScreenOk, Record1Ok, VideoQueued, FeedbackOk, TunnelProof, ModesOk,
    UserPlay, ResourceGranted, AltTeardownOk,
    AudioSetupOk { stream: StreamType, data_port: u16, control_port: u16 },
    Record2Ok, Denied, ResourceLost, Disconnect, Tick,
}

struct Gate {
    stage: Stage,
    supported: bool,
    alt_open: bool,
    proof: bool,
    modes: bool,
    recorded: Option<u64>,
    last_video: Option<u64>,
    last_feedback: Option<u64>,
    deadline: Option<u64>,
    last_time: u64,
    attempts: usize,
}

impl Gate {
    fn new(supported: bool, alt_open: bool) -> Self {
        Self {
            stage: Stage::Screen, supported, alt_open, proof: false, modes: false,
            recorded: None, last_video: None, last_feedback: None,
            deadline: None, last_time: 0, attempts: 0,
        }
    }

    fn stop(&mut self) -> Action {
        self.stage = Stage::Stopped;
        self.deadline = None;
        Action::Stop
    }

    fn advance(&mut self, stage: Stage, action: Action, now: u64) -> Action {
        self.stage = stage;
        self.deadline = Some(now.saturating_add(RESPONSE_MS));
        action
    }

    fn healthy(&self, now: u64) -> bool {
        self.recorded.is_some_and(|t| now.saturating_sub(t) >= STABLE_MS)
            && self.last_video.is_some_and(|t| now.saturating_sub(t) <= RECENT_MS)
            && self.last_feedback.is_some_and(|t| now.saturating_sub(t) <= RECENT_MS)
            && self.proof && self.modes
    }

    fn on(&mut self, event: Event, now: u64) -> Action {
        use Action as A;
        use Event as E;
        use Stage as S;
        if self.stage == S::Stopped { return A::None; }
        if now < self.last_time { return self.stop(); }
        self.last_time = now;
        if self.deadline.is_some_and(|d| now >= d) { return self.stop(); }
        if matches!(event, E::Denied | E::ResourceLost | E::Disconnect) {
            return self.stop();
        }
        // These are observations, not permission to transmit audio.
        match event {
            E::VideoQueued if self.recorded.is_some() => self.last_video = Some(now),
            E::FeedbackOk if self.recorded.is_some() => self.last_feedback = Some(now),
            E::TunnelProof if self.recorded.is_some() => self.proof = true,
            E::ModesOk if self.proof => self.modes = true,
            _ => {}
        }
        match (self.stage, event) {
            (S::Screen, E::ScreenOk) => self.advance(S::Record1, A::Record1, now),
            (S::Record1, E::Record1Ok) => {
                self.recorded = Some(now);
                self.stage = S::Video;
                self.deadline = None;
                A::None
            }
            (S::Video, E::UserPlay) if self.supported && self.attempts == 0 && self.healthy(now) => {
                self.attempts += 1;
                self.advance(S::Resource, A::RequestResource, now)
            }
            (S::Resource, E::ResourceGranted) => {
                if self.alt_open {
                    self.advance(S::AltTeardown, A::TeardownAlt, now)
                } else {
                    self.advance(S::AudioSetup, A::SetupMedia, now)
                }
            }
            (S::AltTeardown, E::AltTeardownOk) => {
                self.alt_open = false;
                self.advance(S::AudioSetup, A::SetupMedia, now)
            }
            (S::AudioSetup, E::AudioSetupOk { stream, data_port, control_port }) => {
                if stream != StreamType::MainHighAudio || data_port == 0 || control_port == 0 {
                    self.stop()
                } else {
                    self.advance(S::Record2, A::Record2, now)
                }
            }
            (S::Record2, E::Record2Ok) => {
                if !self.healthy(now) { return self.stop(); }
                self.stage = S::Media;
                self.deadline = None;
                A::EnableRtp
            }
            (S::Media, E::Tick) if !self.healthy(now) => self.stop(),
            // No out-of-order response or duplicate user input can enable RTP.
            _ => A::None,
        }
    }
}

/// Construct the actual CatPlay descriptor for inspection in this test only.
/// 131 ms is a candidate drawn from the captured receiver's outputLatencyMicros,
/// NOT proof it equals the requested network-buffer latency field.
fn media_descriptor(connection_id: u64, port: u16) -> StreamDescriptionAudio {
    StreamDescriptionAudio::new(
        connection_id, Duration::from_millis(131),
        StreamType::MainHighAudio, AudioFormat::AAC_LC_44100_STEREO,
        AudioType::Media, None, Some(port), false, false, false,
    )
}

fn ready(supported: bool, alt_open: bool) -> Gate {
    let mut g = Gate::new(supported, alt_open);
    assert_eq!(g.on(Event::ScreenOk, 0), Action::Record1);
    assert_eq!(g.on(Event::Record1Ok, 10), Action::None);
    assert_eq!(g.on(Event::UserPlay, 11), Action::None);
    g.on(Event::TunnelProof, 1000);
    g.on(Event::ModesOk, 2000);
    g.on(Event::VideoQueued, 12010);
    g.on(Event::FeedbackOk, 12010);
    g
}

#[test]
fn bmw_test12_order_and_second_record() {
    let mut g = ready(true, true);
    assert_eq!(g.on(Event::UserPlay, 12010), Action::RequestResource);
    assert_eq!(g.on(Event::ResourceGranted, 12100), Action::TeardownAlt);
    assert_eq!(g.on(Event::AltTeardownOk, 12200), Action::SetupMedia);
    assert_eq!(g.on(Event::AudioSetupOk {
        stream: StreamType::MainHighAudio, data_port: 6000, control_port: 6001,
    }, 12300), Action::Record2);
    assert_ne!(g.stage, Stage::Media);
    assert_eq!(g.on(Event::Record2Ok, 12400), Action::EnableRtp);
    assert_eq!(g.on(Event::UserPlay, 12500), Action::None);
    assert_eq!(g.attempts, 1);
    println!("TEST12 order: video -> proof -> resource -> teardown -> SETUP -> RECORD2 -> RTP");
}

#[test]
fn bmw_test12_old_test11_order_blocked() {
    let mut g = Gate::new(true, false);
    g.on(Event::ScreenOk, 0);
    assert_eq!(g.on(Event::UserPlay, 1), Action::None);
    assert_eq!(g.on(Event::ResourceGranted, 2), Action::None);
    assert_eq!(g.on(Event::AudioSetupOk {
        stream: StreamType::MainHighAudio, data_port: 6000, control_port: 6001,
    }, 3), Action::None);
    assert_eq!(g.on(Event::Record2Ok, 4), Action::None);
    assert_eq!(g.attempts, 0);
}

#[test]
fn bmw_test12_missing_proof_or_modes_or_recent_video() {
    for case in 0..4 {
        let mut g = ready(true, false);
        match case {
            0 => g.proof = false,
            1 => g.modes = false,
            2 => g.last_video = Some(10),
            _ => g.last_feedback = Some(10),
        }
        assert_eq!(g.on(Event::UserPlay, 12010), Action::None);
        assert_eq!(g.attempts, 0);
    }
}

#[test]
fn bmw_test12_unsupported_format() {
    let mut g = ready(false, false);
    assert_eq!(g.on(Event::UserPlay, 12010), Action::None);
    assert_eq!(g.attempts, 0);
}

#[test]
fn bmw_test12_refused_resource_never_retries() {
    let mut g = ready(true, true);
    assert_eq!(g.on(Event::UserPlay, 12010), Action::RequestResource);
    assert_eq!(g.on(Event::Denied, 12020), Action::Stop);
    assert_eq!(g.on(Event::UserPlay, 20000), Action::None);
    assert_eq!(g.attempts, 1);
}

#[test]
fn bmw_test12_timeout_each_control_step() {
    for stage in [Stage::Resource, Stage::AltTeardown, Stage::AudioSetup, Stage::Record2] {
        let mut g = ready(true, true);
        g.advance(stage, Action::None, 12010);
        assert_eq!(g.on(Event::Tick, 17010), Action::Stop);
        assert_eq!(g.on(Event::Record2Ok, 17011), Action::None);
    }
}

#[test]
fn bmw_test12_malformed_setup_reply() {
    for (stream, data_port, control_port) in [
        (StreamType::AltAudio, 6000, 6001),
        (StreamType::MainHighAudio, 0, 6001),
        (StreamType::MainHighAudio, 6000, 0),
    ] {
        let mut g = ready(true, false);
        g.on(Event::UserPlay, 12010);
        g.on(Event::ResourceGranted, 12020);
        assert_eq!(g.on(Event::AudioSetupOk {stream, data_port, control_port}, 12030), Action::Stop);
    }
}

#[test]
fn bmw_test12_disconnect_or_revocation_stops_every_stage() {
    for stage in [Stage::Resource, Stage::AltTeardown, Stage::AudioSetup, Stage::Record2, Stage::Media] {
        for event in [Event::Disconnect, Event::ResourceLost] {
            let mut g = ready(true, false);
            g.stage = stage;
            assert_eq!(g.on(event, 12010), Action::Stop);
            assert_eq!(g.on(Event::Record2Ok, 12011), Action::None);
        }
    }
}

#[test]
fn bmw_test12_descriptor_matches_advertised_media() {
    let d = media_descriptor(0, 49573);
    assert_eq!(d.stream_type, StreamType::MainHighAudio);
    assert_eq!(d.audio_format, AudioFormat::AAC_LC_44100_STEREO);
    assert_eq!(d.audio_type, AudioType::Media);
    assert_eq!(d.audio_latency_ms, 131);
    assert_eq!(d.control_port, Some(49573));
    assert_eq!(d.data_port, None);
    assert!(!d.input);
    assert!(!d.supports_high_accuracy_timestamps);
    println!("TEST12 candidate descriptor (offline): {d:?}");
}

#[test]
fn bmw_test12_slow_record2_requires_fresh_video_and_feedback() {
    let mut g = ready(true, false);
    g.on(Event::UserPlay, 12010);
    g.on(Event::ResourceGranted, 12020);
    assert_eq!(g.on(Event::AudioSetupOk {
        stream: StreamType::MainHighAudio, data_port: 6000, control_port: 6001,
    }, 15000), Action::Record2);
    assert_eq!(g.on(Event::Record2Ok, 15010), Action::Stop);
    let mut g = ready(true, false);
    g.on(Event::UserPlay, 12010);
    g.on(Event::ResourceGranted, 12020);
    g.on(Event::VideoQueued, 14999);
    g.on(Event::FeedbackOk, 14999);
    g.on(Event::AudioSetupOk {
        stream: StreamType::MainHighAudio, data_port: 6000, control_port: 6001,
    }, 15000);
    assert_eq!(g.on(Event::Record2Ok, 15010), Action::EnableRtp);
    assert_eq!(g.on(Event::Tick, 18000), Action::Stop);
}
