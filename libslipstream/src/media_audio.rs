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
    last_pcm: Option<std::time::Instant>,
}

#[derive(Default)]
pub struct MediaAudio {
    state: Mutex<State>,
}

impl MediaAudio {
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
                s.frames.clear();
                s.primed = false;
                s.status = READY;
                return true;
            }
        }
        false
    }
    pub fn disable(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.status = UNAVAILABLE;
            s.last_pcm = None;
            s.frames.clear();
            s.primed = false;
        }
    }
    pub fn flush(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.last_pcm = None;
            s.frames.clear();
            s.primed = false;
        }
    }
    /// Non-blocking in the network sense: no wait for a receiver, bounded queue.
    /// Drop malformed PCM and oldest audio on overflow, not the video session.
    pub fn push_pcm(&self, bytes: &[u8]) -> bool {
        if bytes.is_empty() || bytes.len() % 4 != 0 || bytes.len() > MAX_FRAMES*4 {
            return false;
        }
        let Ok(mut s) = self.state.lock() else { return false };
        if s.status == UNAVAILABLE { return false; }
        s.last_pcm = Some(std::time::Instant::now());
        if s.status == PENDING { return true; } // observe only, retain no pre-activation audio
        let incoming = bytes.len()/4;
        let excess = (s.frames.len()+incoming).saturating_sub(MAX_FRAMES);
        s.frames.drain(..excess);
        s.dropped += excess as u64;
        for frame in bytes.chunks_exact(4) {
            s.frames.push_back([i16::from_le_bytes([frame[0],frame[1]]),
                                i16::from_le_bytes([frame[2],frame[3]])]);
        }
        let first = s.received == 0;
        s.received += incoming as u64;
        if first {
            tracing::info!(incoming, "BMW TEST 11: first Android Auto media PCM");
        }
        true
    }
    pub fn fresh_pcm(&self) -> bool {
        self.state.lock().ok().and_then(|s| s.last_pcm)
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2))
    }
    /// Produce exactly 10 ms of output. Prebuffer before beginning; on underrun
    /// return silence and rebuild the buffer. Do not replay old packets.
    pub fn tick(&self) -> [i16; OUTPUT_FRAMES*2] {
        let silence = [0; OUTPUT_FRAMES*2];
        let Ok(mut s) = self.state.lock() else { return silence };
        if s.status != READY { return silence; }
        if !s.primed && s.frames.len() < PREBUFFER { return silence; }
        if s.frames.len() < INPUT_FRAMES {
            s.primed = false;
            return silence;
        }
        s.primed = true;
        let mut input = [[0i16;2];INPUT_FRAMES];
        for frame in &mut input {
            *frame = s.frames.pop_front().unwrap_or([0;2]);
        }
        resample(&input)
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
        let bridge=MediaAudio::default();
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
    fn bmw17b_pending_pcm_is_observed_not_replayed() {
        let bridge=MediaAudio::default();
        bridge.pending();
        assert!(bridge.push_pcm(&pcm(4800,1000,-1000)));
        assert!(bridge.fresh_pcm());
        assert!(bridge.accept());
        assert!(bridge.tick().iter().all(|&x|x==0));
        bridge.flush();
        assert!(!bridge.fresh_pcm());
    }
    #[test]
    fn bmw_test11_bounded_queue_and_stop() {
        let bridge=MediaAudio::default();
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
    fn bmw_test11_rate_and_channels() {
        // Preserve full-scale signed PCM on both channels.
        let output=resample(&[[32767,-32768];INPUT_FRAMES]);
        assert!(output.chunks_exact(2).all(|p|p==[32767,-32768]));
    }
}
