//! Bounded stereo PCM bridge for Android Auto media.
//! AA supplies 48 kHz signed 16-bit little-endian stereo. BMW advertised
//! MainHighAudio AAC-LC 44.1 kHz stereo. No microphone or call data enters here.
use std::collections::VecDeque;
use std::sync::Mutex;

pub const UNAVAILABLE: i32 = 0;
pub const PENDING: i32 = 1;
pub const READY: i32 = 2;
const INPUT_FRAMES: usize = 480;
const OUTPUT_FRAMES: usize = 441;
const MAX_FRAMES: usize = 9600; // 200 ms
const PREBUFFER: usize = 1920; // 40 ms, AA may deliver bursty PCM

#[derive(Default)]
struct State {
    status: i32,
    frames: VecDeque<[i16;2]>,
    primed: bool,
    received: u64,
    dropped: u64,
    underruns: u64,
    overflows: u64,
    flushed: u64,
    silence_frames: u64,
    peak_depth: usize,
    last_packet: Option<std::time::Instant>,
    max_gap_ms: u64,
    resource_muted: bool,
    resource_discarded: u64,
    resume_at: Option<std::time::Instant>,
    first_after_flush: bool,
    pcm_recovery_at: Option<std::time::Instant>,
    buffering_since: Option<std::time::Instant>,
    prebuffer_silence: u64,
    resource_silence: u64,
}

/// Separate experimental profile, not enabled by TEST24's standard APK.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferProfile { Baseline, Experimental300 }
impl BufferProfile {
    fn max_frames(self) -> usize {
        match self { Self::Baseline=>MAX_FRAMES,Self::Experimental300=>14400 }
    }
    fn prebuffer(self) -> usize {
        match self { Self::Baseline=>PREBUFFER,Self::Experimental300=>9600 }
    }
}
pub struct MediaAudio {
    state: Mutex<State>,
    profile: BufferProfile,
}
impl Default for MediaAudio {
    fn default() -> Self {
        Self::with_profile(if cfg!(feature="pcm-buffer-experiment") {
            BufferProfile::Experimental300
        } else { BufferProfile::Baseline })
    }
}

impl MediaAudio {
    pub fn with_profile(profile: BufferProfile) -> Self {
        Self { state:Mutex::new(State::default()),profile }
    }
    pub(crate) fn set_resource_muted(&self, muted: bool) {
        if let Ok(mut s)=self.state.lock() {
            if s.resource_muted == muted { return; }
            s.resource_muted=muted;
            s.flushed+=s.frames.len() as u64;
            s.frames.clear();s.primed=false;s.last_packet=None;s.buffering_since=None;
            s.resume_at=if muted {None} else {Some(std::time::Instant::now())};
            tracing::info!(muted,"BMW TEST 24: media resource mute transition");
        }
    }
    pub fn status(&self) -> i32 {
        self.state.lock().map(|s|s.status).unwrap_or(UNAVAILABLE)
    }
    pub fn pending(&self) {
        if let Ok(mut s) = self.state.lock() {
            if s.status == UNAVAILABLE {
                s.status = PENDING;
            }
        }
    }
    pub fn accept(&self) -> bool {
        if let Ok(mut s) = self.state.lock() {
            if s.status == PENDING {
                s.status = READY;
                return true;
            }
        }
        false
    }
    pub fn disable(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.status = UNAVAILABLE;
            s.flushed += s.frames.len() as u64;
            s.frames.clear();
            s.primed = false;
            s.buffering_since=None;
            s.last_packet = None;
        }
    }
    pub fn flush(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.flushed += s.frames.len() as u64;
            s.frames.clear();
            s.primed = false;
            s.buffering_since=None;
            s.last_packet = None;
            s.first_after_flush=true;
            s.pcm_recovery_at=None;
        }
    }
    /// Non-blocking in the network sense: no wait for a receiver, bounded queue.
    /// Drop malformed PCM and oldest audio on overflow, not the video session.
    pub fn push_pcm(&self, bytes: &[u8]) -> bool {
        if bytes.is_empty() || bytes.len() % 4 != 0 || bytes.len() > MAX_FRAMES*4 {
            return false;
        }
        let Ok(mut s) = self.state.lock() else { return false };
        if s.status != READY { return false; }
        let incoming = bytes.len()/4;
        if s.resource_muted {
            s.resource_discarded+=incoming as u64;
            return false;
        }
        let now=std::time::Instant::now();
        if let Some(last)=s.last_packet { s.max_gap_ms=s.max_gap_ms.max(now.duration_since(last).as_millis() as u64); }
        s.last_packet=Some(now);
        if s.first_after_flush {
            s.first_after_flush=false;
            s.pcm_recovery_at=Some(now);
        }
        let excess = (s.frames.len()+incoming).saturating_sub(self.profile.max_frames());
        s.frames.drain(..excess);
        s.dropped += excess as u64;
        if excess>0 { s.overflows+=1; }
        for frame in bytes.chunks_exact(4) {
            s.frames.push_back([i16::from_le_bytes([frame[0],frame[1]]),
                                i16::from_le_bytes([frame[2],frame[3]])]);
        }
        s.peak_depth=s.peak_depth.max(s.frames.len());
        let first = s.received == 0;
        s.received += incoming as u64;
        if first {
            tracing::info!(incoming, "BMW TEST 11: first Android Auto media PCM");
        }
        true
    }
    pub fn log_stats(&self) {
        if let Ok(s)=self.state.lock() {
            tracing::info!(profile=?self.profile, prebuffer_ms=self.profile.prebuffer()/48, capacity_ms=self.profile.max_frames()/48, received_frames=s.received, queue_depth=s.frames.len(), queue_depth_ms=s.frames.len()/48, peak_depth=s.peak_depth, peak_depth_ms=s.peak_depth/48,
                resource_muted=s.resource_muted, resource_discarded_frames=s.resource_discarded,
                underruns=s.underruns, overflows=s.overflows, overflow_discarded_frames=s.dropped,
                flush_discarded_frames=s.flushed, silence_output_frames=s.silence_frames,
                prebuffer_silence_frames=s.prebuffer_silence, resource_silence_frames=s.resource_silence,
                max_packet_gap_ms=s.max_gap_ms, "BMW TEST 23: PCM buffer statistics");
        }
    }
    /// Produce exactly 10 ms of output. Prebuffer before beginning; on underrun
    /// return silence and rebuild the buffer. Do not replay old packets.
    pub fn tick(&self) -> [i16; OUTPUT_FRAMES*2] {
        let silence = [0; OUTPUT_FRAMES*2];
        let Ok(mut s) = self.state.lock() else { return silence };
        if s.status != READY { return silence; }
        // Keep existing RTP clock moving with silence, never feed captured
        // media while BMW owns mainAudio or is using native speech/calls.
        if s.resource_muted { s.silence_frames+=OUTPUT_FRAMES as u64; s.resource_silence+=OUTPUT_FRAMES as u64; return silence; }
        if !s.primed && s.frames.len() < self.profile.prebuffer() {
            s.buffering_since.get_or_insert_with(std::time::Instant::now);
            s.silence_frames+=OUTPUT_FRAMES as u64;s.prebuffer_silence+=OUTPUT_FRAMES as u64;return silence;
        }
        if s.frames.len() < INPUT_FRAMES {
            if s.primed { s.underruns+=1; s.buffering_since=Some(std::time::Instant::now()); }
            s.silence_frames+=OUTPUT_FRAMES as u64;
            s.primed = false;
            return silence;
        }
        if !s.primed {
            if let Some(at)=s.buffering_since.take(){tracing::info!(elapsed_ms=at.elapsed().as_millis() as u64, depth=s.frames.len(), "BMW TEST 25: PCM prebuffer ready");}
        }
        s.primed = true;
        let mut input = [[0i16;2];INPUT_FRAMES];
        for frame in &mut input {
            *frame = s.frames.pop_front().unwrap_or([0;2]);
        }
        let out=resample(&input);
        if out.iter().any(|&v|v!=0) {
            if let Some(at)=s.resume_at.take(){ tracing::info!(resume_ms=at.elapsed().as_millis() as u64,"BMW TEST 24: nonzero PCM resumed after resource return"); }
            if let Some(at)=s.pcm_recovery_at.take(){ tracing::info!(resume_ms=at.elapsed().as_millis() as u64,"BMW TEST 24: first PCM after flush to nonzero encoder output"); }
        }
        out
    }
}

/// 480 -> 441 frames per exact 10 ms; independent left/right interpolation.
/// This diagnostic linear converter is not a production anti-aliasing filter.
fn resample(input: &[[i16;2];INPUT_FRAMES]) -> [i16;OUTPUT_FRAMES*2] {
    let mut output = [0i16;OUTPUT_FRAMES*2];
    for n in 0..OUTPUT_FRAMES {
        let pos=n*160;
        let index=pos/147;
        let frac=(pos%147) as i32;
        for c in 0..2 {
            let a=i32::from(input[index][c]);
            let b=i32::from(input[index+1][c]);
            output[2*n+c]=((a*(147-frac)+b*frac)/147) as i16;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pcm(frames: usize, l: i16, r: i16) -> Vec<u8> {
        let mut bytes=Vec::with_capacity(frames*4);
        for _ in 0..frames { bytes.extend(l.to_le_bytes()); bytes.extend(r.to_le_bytes()); }
        bytes
    }
    #[test]
    fn bmw_test11_stereo_conversion() {
        let bridge=MediaAudio::with_profile(BufferProfile::Baseline);
        assert!(!bridge.push_pcm(&pcm(480,100,-100)));
        bridge.pending();
        assert!(bridge.accept());
        assert!(!bridge.push_pcm(&[0,0,0]));
        assert!(bridge.push_pcm(&pcm(4800,1000,-1000)));
        for _ in 0..10 {
            let tick=bridge.tick();
            assert_eq!(tick.len(),882);
            assert!(tick.chunks_exact(2).all(|p|p==[1000,-1000]));
        }
        assert!(bridge.tick().iter().all(|v|*v==0));
    }
    #[test]
    fn bmw_test11_bounded_queue_and_stop() {
        let bridge=MediaAudio::with_profile(BufferProfile::Baseline);
        bridge.pending();
        assert!(bridge.accept());
        assert!(bridge.push_pcm(&pcm(MAX_FRAMES,1,1)));
        assert!(bridge.push_pcm(&pcm(MAX_FRAMES,2,-2)));
        let tick=bridge.tick();
        assert!(tick.chunks_exact(2).all(|p|p==[2,-2]));
        bridge.flush();
        assert!(bridge.tick().iter().all(|v|*v==0));
        bridge.disable();
        assert!(!bridge.push_pcm(&pcm(480,3,3)));
        assert!(!bridge.accept());
    }
    #[test]
    fn bmw23_pcm_counters_do_not_change_queue_policy() {
        let b=MediaAudio::with_profile(BufferProfile::Baseline); b.pending(); assert!(b.accept());
        assert!(b.push_pcm(&pcm(MAX_FRAMES,1,1)));
        assert!(b.push_pcm(&pcm(MAX_FRAMES,2,2)));
        for _ in 0..MAX_FRAMES/INPUT_FRAMES { b.tick(); }
        b.tick();
        assert!(b.push_pcm(&pcm(INPUT_FRAMES,3,3))); b.flush();
        let s=b.state.lock().unwrap();
        assert_eq!(s.overflows,1); assert_eq!(s.dropped,MAX_FRAMES as u64);
        assert_eq!(s.peak_depth,MAX_FRAMES); assert_eq!(s.underruns,1);
        assert_eq!(s.silence_frames,OUTPUT_FRAMES as u64);
        assert_eq!(s.flushed,INPUT_FRAMES as u64); assert!(s.frames.is_empty());
    }
    #[test]
    fn bmw24_resource_mute_drops_old_and_new_pcm_then_resumes() {
        let b=MediaAudio::with_profile(BufferProfile::Baseline);b.pending();assert!(b.accept());
        assert!(b.push_pcm(&pcm(4800,1000,1000)));
        b.set_resource_muted(true);
        assert!(!b.push_pcm(&pcm(4800,2000,2000)));
        assert!(b.tick().iter().all(|v|*v==0));
        b.set_resource_muted(false);
        assert!(b.tick().iter().all(|v|*v==0));
        assert!(b.push_pcm(&pcm(4800,3000,-3000)));
        assert!(b.tick().chunks_exact(2).all(|p|p==[3000,-3000]));
        let s=b.state.lock().unwrap();
        assert_eq!(s.resource_discarded,4800);assert_eq!(s.flushed,4800);
    }
    #[test]
    fn bmw24_buffer_gap_comparison() {
        let baseline=MediaAudio::with_profile(BufferProfile::Baseline);
        let experiment=MediaAudio::with_profile(BufferProfile::Experimental300);
        let input=pcm(480,1000,-1000);
        for b in [&baseline,&experiment] {
            b.pending();assert!(b.accept());
            // Same deterministic 10ms cadence, let both prefill and run.
            for _ in 0..50 { assert!(b.push_pcm(&input)); b.tick(); }
        }
        let before_base=baseline.state.lock().unwrap().silence_frames;
        let before_exp=experiment.state.lock().unwrap().silence_frames;
        // Ten missing 10ms ticks: a conservative 100ms modeled gap.
        // Not a replay of the actual phone trace.
        for _ in 0..10 { baseline.tick();experiment.tick(); }
        {
            let b=baseline.state.lock().unwrap();
            let e=experiment.state.lock().unwrap();
            assert_eq!(b.underruns,1);assert!(b.silence_frames>before_base);
            assert_eq!(e.underruns,0);assert_eq!(e.silence_frames,before_exp);
            assert!(e.frames.len()<=14400);
            println!("TEST25 BUFFER simulated 100ms gap: baseline underruns={} silence_frames={} experimental underruns={} silence_frames={}",b.underruns,b.silence_frames-before_base,e.underruns,e.silence_frames-before_exp);
        }
        for _ in 0..30 { baseline.push_pcm(&input);baseline.tick();experiment.push_pcm(&input);experiment.tick(); }
        assert_eq!(experiment.state.lock().unwrap().overflows,0);
    }
    #[test]
    fn bmw24_buffer_experiment_has_hard_cap_and_flush() {
        let b=MediaAudio::with_profile(BufferProfile::Experimental300);
        b.pending();assert!(b.accept());
        assert!(b.push_pcm(&pcm(9600,1,1)));
        assert!(b.push_pcm(&pcm(9600,2,2)));
        {
            let s=b.state.lock().unwrap();
            assert_eq!(s.frames.len(),14400);assert_eq!(s.dropped,4800);
            assert_eq!(s.overflows,1);
        }
        b.flush();assert!(b.tick().iter().all(|v|*v==0));
        assert!(b.push_pcm(&pcm(9120,3,-3)));
        assert!(b.tick().iter().all(|v|*v==0));
        assert!(b.push_pcm(&pcm(480,3,-3)));
        assert!(b.tick().chunks_exact(2).all(|p|p==[3,-3]));
    }
    #[test]
    fn bmw25_buffer_bursty_arrival_and_reprime() {
        let b=MediaAudio::with_profile(BufferProfile::Experimental300);
        b.pending();assert!(b.accept());
        // Five 20ms input packets every 100ms. Same average input/output
        // rate, no unbounded accumulation; once primed, gaps stay covered.
        for _ in 0..2 {
            assert!(b.push_pcm(&pcm(4800,1000,-1000)));
            // Prebuffer deliberately accumulated before beginning.
        }
        assert!(b.tick().chunks_exact(2).all(|p|p==[1000,-1000]));
        for _ in 0..100 {
            assert!(b.push_pcm(&pcm(4800,1000,-1000)));
            for _ in 0..10 {assert!(b.tick().chunks_exact(2).all(|p|p==[1000,-1000]));}
            assert!(b.state.lock().unwrap().frames.len()<=14400);
        }
        {let s=b.state.lock().unwrap();assert_eq!(s.underruns,0);assert_eq!(s.overflows,0);}
        for _ in 0..30 {b.tick();}
        assert_eq!(b.state.lock().unwrap().underruns,1);
        b.flush();
        assert!(b.push_pcm(&pcm(9120,3000,-3000)));
        assert!(b.tick().iter().all(|v|*v==0));
        assert!(b.push_pcm(&pcm(480,3000,-3000)));
        assert!(b.tick().chunks_exact(2).all(|p|p==[3000,-3000]));
    }
    #[test]
    fn bmw24_buffer_feature_selects_expected_default() {
        let expected=if cfg!(feature="pcm-buffer-experiment") {BufferProfile::Experimental300}
            else {BufferProfile::Baseline};
        assert_eq!(MediaAudio::default().profile,expected);
    }
    #[test]
    fn bmw_test11_rate_and_channels() {
        // Preserve full-scale signed PCM on both channels.
        let output=resample(&[[32767,-32768];INPUT_FRAMES]);
        assert!(output.chunks_exact(2).all(|p|p==[32767,-32768]));
    }
}
