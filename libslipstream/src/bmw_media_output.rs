//! TEST22: automatic one-shot media activation after the TEST21 readiness gates.
//! No fixed playback deadline; preserve stop and receiver ownership guards.
use std::{sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use catplay_carplay::{audio::{AudioRecorder,AudioSinkBox},
    carplay_tx::{AirPlayTransmitter,AirPlayTransmitterProxyRef},
    msg::{AudioFormat,AudioType,StreamType},rtsp_frame::RtspResult};
use tokio_util::sync::CancellationToken;
use crate::media_audio::MediaAudio;

#[derive(Default)]
struct Readiness { video:Option<Instant>,pcm:Option<Instant>,requested:bool,consumed:bool }
#[derive(Default)]
pub struct Output {
    ready:Mutex<Readiness>,
    pub bridge:Arc<MediaAudio>,
    pub started:AtomicBool,
    pub granted:CancellationToken,
    pub stop:CancellationToken,
}
fn fresh(t:Option<Instant>)->bool { t.is_some_and(|v|v.elapsed()<Duration::from_secs(2)) }
impl Output {
    pub fn video_ready(&self) {if let Ok(mut r)=self.ready.lock(){r.video=Some(Instant::now());}}
    pub(crate) fn video_unready(&self) {if let Ok(mut r)=self.ready.lock(){r.video=None;}}
    pub fn observe_pcm(&self,pcm:&[u8])->bool {
        if self.stop.is_cancelled() || pcm.is_empty() || pcm.len()>38400 || pcm.len()%4!=0 {return false;}
        if let Ok(mut r)=self.ready.lock(){r.pcm=Some(Instant::now());}else{return false;}
        self.bridge.push_pcm(pcm)
    }
    pub fn flush(&self) {
        if let Ok(mut r)=self.ready.lock(){r.pcm=None;}
        self.bridge.flush();
    }
    pub fn fresh(&self)->bool {
        !self.stop.is_cancelled() && self.ready.lock().is_ok_and(|r|fresh(r.video)&&fresh(r.pcm))
    }
    // Only the production command loop calls this after checking resources.
    // A session can open 102 at most once, even after a later failure.
    pub(crate) fn take_auto_request(&self)->bool {
        if let Ok(mut r)=self.ready.lock() {
            if !self.stop.is_cancelled() && !r.consumed && fresh(r.video) && fresh(r.pcm) {
                r.consumed=true;
                return true;
            }
        }
        false
    }
    // A receiver transaction superseded an ownership request before any
    // audio SETUP was issued. Only this pre-grant case may re-arm.
    pub(crate) fn release_unsubmitted_request(&self) {
        if self.granted.is_cancelled() || self.started.load(Ordering::Acquire) || self.stop.is_cancelled() {return;}
        if let Ok(mut r)=self.ready.lock(){r.consumed=false;r.requested=false;r.pcm=None;}
        self.bridge.flush();
    }
    // Before the gate opens, require fresh PCM as in TEST21. Afterward,
    // a paused source is not a network failure: the bridge emits silence.
    // The video freshness and ownership guards still apply.
    pub(crate) fn healthy(&self)->bool {
        !self.stop.is_cancelled() && self.ready.lock().is_ok_and(|r|
            fresh(r.video) && (self.started.load(Ordering::Acquire) || fresh(r.pcm)))
    }
    pub fn request(&self)->bool {
        if self.stop.is_cancelled(){return false;}
        if let Ok(mut r)=self.ready.lock(){
            if fresh(r.video)&&fresh(r.pcm)&&!r.requested&&!r.consumed {r.requested=true;return true;}
        }
        false
    }
    pub fn take_request(&self)->bool {
        if let Ok(mut r)=self.ready.lock(){
            if r.requested&&!r.consumed{
                r.consumed=true;
                return fresh(r.video)&&fresh(r.pcm)&&!self.stop.is_cancelled();
            }
        }
        false
    }
}
pub(crate) struct Recorder {
    sink:Option<Arc<Mutex<AudioSinkBox<i16>>>>,
    bridge:Arc<MediaAudio>,
    gate:CancellationToken,
    stop:CancellationToken,
    worker:Option<tokio::task::JoinHandle<()>>,
}
impl Recorder {
    pub(crate) fn new(bridge:Arc<MediaAudio>,gate:CancellationToken,stop:CancellationToken)->Self {
        Self{sink:None,bridge,gate,stop,worker:None}
    }
}
impl AudioRecorder for Recorder {
    type Sample=i16;
    fn init(&mut self,sink:AudioSinkBox<i16>)->RtspResult<()> {
        self.sink=Some(Arc::new(Mutex::new(sink)));Ok(())
    }
    fn start(&mut self){
        self.stop(false);
        let Some(sink)=self.sink.clone()else{return};
        let bridge=self.bridge.clone();let gate=self.gate.clone();let stop=self.stop.clone();
        self.worker=Some(tokio::spawn(async move{
            tokio::select!{biased;_=stop.cancelled()=>return,_=gate.cancelled()=>{}}
            let mut tick=tokio::time::interval(Duration::from_millis(10));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut first=true;
            let mut stats_at=Instant::now();
            let mut previous_tick:Option<Instant>=None;
            let mut late_ticks=0u64;let mut max_tick_gap_ms=0u64;let mut sink_full_ticks=0u64;
            let mut encoder_input_frames=0u64;let mut encoder_write_ticks=0u64;let mut min_sink_writable=usize::MAX;
            loop {
                tokio::select!{biased;_=stop.cancelled()=>break,_=tick.tick()=>{}}
                let now=Instant::now();
                if let Some(prev)=previous_tick {
                    let gap=now.duration_since(prev).as_millis() as u64;
                    max_tick_gap_ms=max_tick_gap_ms.max(gap);
                    if gap>=20 {late_ticks+=gap/10-1;}
                }
                previous_tick=Some(now);
                if stats_at.elapsed()>=Duration::from_secs(5) {
                    bridge.log_stats();
                    tracing::info!(estimated_missed_ticks=late_ticks,max_tick_gap_ms,sink_full_ticks,encoder_input_frames,encoder_write_ticks,min_sink_writable,
                        "BMW TEST 25: audio scheduler statistics");
                    stats_at=Instant::now();
                }
                let Ok(mut s)=sink.lock()else{break};
                if stop.is_cancelled(){break;}
                let writable=s.writable();min_sink_writable=min_sink_writable.min(writable);
                if writable>=882 {
                    let mut pcm=bridge.tick();
                    // Diagnostic volume cap; retain both channels independently.
                    for v in &mut pcm {*v/=4;}
                    if first&&pcm.iter().any(|&v|v!=0){
                        first=false;
                        tracing::info!("BMW TEST 17B: nonzero PCM written to encoder");
                    }
                    s.write(&pcm);
                    encoder_input_frames+=441;encoder_write_ticks+=1;
                } else {sink_full_ticks+=1;}
            }
        }));
    }
    fn stop(&mut self,_drain:bool){if let Some(w)=self.worker.take(){w.abort();}}
}
impl Drop for Recorder {fn drop(&mut self){self.stop(false);}}

/// TEST18 isolates the acknowledged AltAudio teardown from any new audio SETUP.
/// The production diagnostic never opens stream 102 or releases PCM.
pub(crate) async fn observe_after_teardown(
    tx: AirPlayTransmitterProxyRef, output: Arc<Output>, duration: Duration,
) -> eyre::Result<()> {
    let deadline = tokio::time::sleep(duration);
    tokio::pin!(deadline);
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tracing::info!("BMW TEST 18: AltAudio closed; observation only, no MainHighAudio SETUP");
    loop {
        tokio::select! {
            biased;
            _ = output.stop.cancelled() => return Err(eyre::eyre!("observation cancelled")),
            err = tx.closed() => return Err(eyre::eyre!("transmitter closed during observation: {err:?}")),
            _ = tick.tick() => {
                if !output.fresh() { return Err(eyre::eyre!("PCM/video stale during observation")); }
            }
            _ = &mut deadline => {
                if !output.fresh() { return Err(eyre::eyre!("PCM/video stale at observation end")); }
                tracing::info!("BMW TEST 18: observation completed; no stream 102 requested");
                return Ok(());
            }
        }
    }
}

// Build-time independent experiment. No changes to PCM/encoder/RTP pacing.
pub(crate) const MAIN_HIGH_AUDIO_LATENCY_MS:u64=if cfg!(feature="bmw-media-latency-1000"){1000}else{100};

pub(crate) async fn run(tx:AirPlayTransmitterProxyRef, output:Arc<Output>)->eyre::Result<()> {
    // TEST21: initial session RECORD already succeeded. Do not repeat it.
    tracing::info!(audio_latency_ms=MAIN_HIGH_AUDIO_LATENCY_MS,"BMW TEST 27: MainHighAudio SETUP latency");
    run_with_latency(tx,output,false,Duration::from_millis(MAIN_HIGH_AUDIO_LATENCY_MS)).await
}

pub(crate) async fn run_sequence(tx:AirPlayTransmitterProxyRef, output:Arc<Output>, second_record:bool)->eyre::Result<()> {
    run_with_latency(tx,output,second_record,Duration::from_millis(100)).await
}

// This alternative is only exposed in the host regression binary.
#[cfg(test)]
pub(crate) async fn run_latency_bench(tx:AirPlayTransmitterProxyRef,output:Arc<Output>,ms:u64)->eyre::Result<()> {
    assert!(matches!(ms,100|150|200|1000));
    run_with_latency(tx,output,false,Duration::from_millis(ms)).await
}

async fn run_with_latency(tx:AirPlayTransmitterProxyRef, output:Arc<Output>, second_record:bool, latency:Duration)->eyre::Result<()> {
    use eyre::eyre;
    let gate=CancellationToken::new();
    let _stop=output.stop.clone().drop_guard();
    let bridge=output.bridge.clone();
    struct Disable(Arc<MediaAudio>);
    impl Drop for Disable {fn drop(&mut self){self.0.disable();self.0.log_stats();}}
    let _disable=Disable(bridge.clone());
    if !output.fresh(){return Err(eyre!("stale PCM or video before SETUP"));}
    bridge.pending();
    let recorder=Recorder::new(bridge.clone(),gate.clone(),output.stop.clone());
    tracing::info!("BMW TEST 17B: opening MainHighAudio once");
    let audio=tokio::select!{
        biased;
        _=output.stop.cancelled()=>return Err(eyre!("media cancelled")),
        v=tokio::time::timeout(Duration::from_secs(6),tx.setup_audio(latency,
            StreamType::MainHighAudio,AudioFormat::AAC_LC_44100_STEREO,AudioType::Media,None,Box::new(recorder)))=>v??,
    };
    tracing::info!("BMW TEST 17B: MainHighAudio SETUP acknowledged; no PCM released");
    if !output.fresh(){return Err(eyre!("PCM/video stale after SETUP"));}
    if second_record {
        tokio::select!{
            biased;
            _=output.stop.cancelled()=>return Err(eyre!("media cancelled")),
            v=tokio::time::timeout(Duration::from_secs(3),tx.record())=>v??,
        }
    }
    if !output.fresh()||!bridge.accept(){return Err(eyre!("media gate not ready"));}
    if second_record {
        tracing::info!("BMW TEST 17B: RECORD2 acknowledged; PCM gate open");
    } else {
        tracing::info!("BMW TEST 21: SETUP acknowledged; no second RECORD; PCM gate open");
    }
    gate.cancel();
    output.started.store(true,Ordering::Release);
    tracing::info!("BMW TEST 22: continuous media; no fixed playback deadline");
    tokio::select! {
        biased;
        _=output.stop.cancelled()=>{},
        err=tx.closed()=>return Err(eyre!("media transmitter closed: {err:?}")),
    }
    output.stop.cancel();
    drop(audio);
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn bmw17b_manual_fresh_one_shot(){
        let o=Output::default();
        assert!(!o.request());o.video_ready();
        assert!(!o.request());assert!(!o.observe_pcm(&[0;4]));
        assert!(o.request());assert!(!o.request());assert!(o.take_request());assert!(!o.take_request());
        assert_eq!(o.bridge.status(),crate::media_audio::UNAVAILABLE);
        o.flush();assert!(!o.fresh());
        o.stop.cancel();assert!(!o.request());
    }
    #[test]
    fn bmw22_automatic_request_requires_fresh_video_and_pcm_once(){
        let o=Output::default();
        assert!(!o.take_auto_request());
        o.video_ready();
        assert!(!o.take_auto_request());
        assert!(!o.observe_pcm(&[0;4]));
        assert!(o.take_auto_request());
        assert!(!o.take_auto_request());
        o.flush();
        assert!(!o.healthy());
        o.stop.cancel();
        assert!(!o.take_auto_request());
    }
    #[test]
    fn bmw29_superseded_pre_setup_grant_needs_new_pcm_and_never_reopens() {
        let o=Output::default();
        o.video_ready();o.observe_pcm(&[0;4]);
        assert!(o.take_auto_request());
        o.release_unsubmitted_request();
        assert!(!o.take_auto_request());
        o.observe_pcm(&[0;4]);assert!(o.take_auto_request());
        o.granted.cancel();o.release_unsubmitted_request();
        o.observe_pcm(&[0;4]);assert!(!o.take_auto_request());
    }
    #[test]
    fn bmw25_video_freshness_recovers_without_second_media_request(){
        let o=Output::default();o.observe_pcm(&[0;4]);
        o.video_ready();o.video_unready();assert!(!o.take_auto_request());
        o.video_ready();assert!(o.take_auto_request());
        o.video_unready();o.video_ready();assert!(!o.take_auto_request());
    }
    #[test]
    fn bmw22_pause_allowed_only_after_gate_with_live_video(){
        let o=Output::default();
        o.video_ready();o.observe_pcm(&[0;4]);
        assert!(o.healthy());
        o.flush();
        assert!(!o.healthy());
        o.started.store(true,Ordering::Release);
        assert!(o.healthy());
        o.ready.lock().unwrap().video=None;
        assert!(!o.healthy());
        o.video_ready();
        o.stop.cancel();
        assert!(!o.healthy());
    }
    #[tokio::test]
    async fn bmw17b_recorder_gated(){
        use catplay_carplay::audio::AudioSink;
        use std::sync::atomic::AtomicUsize;
        struct Count(Arc<AtomicUsize>);
        impl AudioSink for Count {
            type Sample=i16;
            fn writable(&mut self)->usize{8192}
            fn write(&mut self,pcm:&[i16]){assert!(pcm.iter().all(|v|v.abs()<=8192));self.0.fetch_add(pcm.len(),Ordering::SeqCst);}
        }
        let count=Arc::new(AtomicUsize::new(0));
        let bridge=Arc::new(MediaAudio::default());bridge.pending();assert!(bridge.accept());
        let gate=CancellationToken::new();let stop=CancellationToken::new();
        let mut r=Recorder::new(bridge,gate.clone(),stop.clone());
        r.init(Box::new(Count(count.clone()))).unwrap();r.start();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(count.load(Ordering::SeqCst),0);
        gate.cancel();tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(count.load(Ordering::SeqCst)>0);
        stop.cancel();r.worker.take().unwrap().await.unwrap();
        let n=count.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(count.load(Ordering::SeqCst),n);
    }
}
