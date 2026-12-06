#!/usr/bin/env python3
"""Bounded feedback during pending audio SETUP; TEST17B experimental."""
import os
from pathlib import Path

root = Path(os.environ.get("CARGO_HOME", str(Path.home()/".cargo")))
matches = [
    p for p in (root/"git/checkouts").glob("catplay-*/*/carplay/catplay_carplay/src/carplay_tx/transmitter_impl.rs")
    if p.parents[3].parent.name.startswith("0f3262c")
]
# Cargo checkout directory names vary in length but must match locked commit.
if len(matches) != 1:
    raise SystemExit(f"Expected one locked CatPlay checkout, got {matches!r}")
path = matches[0]
src = path.read_text()
old = '''        info!("Audio setup request to send: {setup:?}");

        let resp = client.setup(setup).await?;'''
new = '''        info!("Audio setup request to send: {setup:?}");

        // TEST14 bench: only the audio SETUP wait is modified.
        // Control transport is already independent; allow a single bounded
        // feedback request at a time while the audio response is pending.
        let setup_client = client.with_timeout(Duration::from_secs(5));
        let feedback_client = client.with_timeout(Duration::from_millis(650));
        let setup_response = setup_client.setup(setup);
        tokio::pin!(setup_response);
        let feedback = async {
            let mut tick = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(1),
                Duration::from_secs(1),
            );
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                match feedback_client.feedback_payload().await {
                    Ok(_) => info!("BMW TEST14: feedback completed during pending audio SETUP"),
                    Err(RtspError::Timeout) => {
                        // Feedback is auxiliary. Do not retry it or cancel the
                        // independent SETUP future on a feedback-only timeout.
                        info!("BMW TEST20: feedback timeout; waiting for independent SETUP deadline");
                        std::future::pending::<()>().await;
                    }
                    Err(err) => return Err(err),
                };
            }
            #[allow(unreachable_code)]
            Ok::<(), RtspError>(())
        };
        let resp = tokio::select! {
            biased;
            result = &mut setup_response => result?,
            result = feedback => {
                result?;
                return Err(RtspError::Closed);
            }
        };'''
if src.count(old) != 1:
    raise SystemExit("Audio SETUP anchor absent or already patched")
src = src.replace(old,new)
# Bench-only candidate: expose actual encoder samples per access unit for
# MainHighAudio AAC-LC. Do not change other stream descriptors or latency.
anchor = "        let _sample_rate = encoder.output_type().sample_rate;"
if src.count(anchor) != 1:
    raise SystemExit("TEST20B encoder anchor absent or ambiguous")
src = src.replace(anchor, anchor + '''
        if stream_type == StreamType::MainHighAudio && audio_format == AudioFormat::AAC_LC_44100_STEREO {
            desc.spf = Some(encoder.output_type().frames_per_packet as u64);
            info!("BMW TEST20B: media samples per access unit {:?}", desc.spf);
        }''')
path.write_text(src)
print("TEST20: independent pending SETUP feedback deadline patch applied; experimental")

# TEST21 instrumentation only: report first successful local UDP submission
# for MainHighAudio. This is not a receiver acknowledgment.
rtp_path = path.parent.parent / "rtp/record/rtp_session_tx.rs"
rtp = rtp_path.read_text()
def replace_once(text, old, new):
    if text.count(old) != 1:
        raise SystemExit("TEST21 RTP anchor absent or ambiguous: " + old)
    return text.replace(old, new)
rtp = replace_once(rtp, "    recorder_sink: Option<AudioRecorderBox<E::Sample>>,", """    recorder_sink: Option<AudioRecorderBox<E::Sample>>,
    stream_type: StreamType,
    first_sent: bool,""")
rtp = replace_once(rtp, "            recorder_sink: Some(recoder),", """            recorder_sink: Some(recoder),
            stream_type,
            first_sent: false,""")
rtp = replace_once(rtp, "        if let Some(recorder) = self.recorder.as_mut()", """        let first_sent = &mut self.first_sent;
        let stream_type = self.stream_type;
        if let Some(recorder) = self.recorder.as_mut()""")
rtp = replace_once(rtp, "                match peer.send_multiple(batch) {", """                let result = peer.send_multiple(batch);
                if let Ok(n) = &result {
                    if *n > 0 && !*first_sent && stream_type == StreamType::MainHighAudio {
                        *first_sent = true;
                        log::info!("BMW TEST21: first MainHighAudio RTP UDP submission succeeded, packets={n}");
                    }
                }
                match result {""")
rtp_path.write_text(rtp)
print("TEST21: first successful local MainHighAudio UDP submission instrumentation applied")

# TEST23 diagnostics only. Count per-stream local UDP submissions and gaps.
# No change to codec, RTP header, cipher, timing, socket or send decisions.
rtp = rtp_path.read_text()
rtp = replace_once(rtp, "    first_sent: bool,", """    first_sent: bool,
    stats: BmwRtpStats,""")
rtp = replace_once(rtp, "            first_sent: false,", """            first_sent: false,
            stats: BmwRtpStats::default(),""")
rtp = replace_once(rtp, "        let first_sent = &mut self.first_sent;", """        let first_sent = &mut self.first_sent;
        let stats = &mut self.stats;""")
rtp = replace_once(rtp, "                let result = peer.send_multiple(batch);", """                let result = peer.send_multiple(batch);
                if matches!(stream_type, StreamType::AltAudio | StreamType::MainHighAudio) {
                    let sent = result.as_ref().map(|n| *n).unwrap_or(0).min(packets_prepared);
                    stats.observe(stream_type, batch, sent);
                }""")
rtp = replace_once(rtp, "impl<E: AudioEncoder> Drop for RtpSessionTx<E> {\n    fn drop(&mut self) {", """impl<E: AudioEncoder> Drop for RtpSessionTx<E> {
    fn drop(&mut self) {
        if matches!(self.stream_type, StreamType::AltAudio | StreamType::MainHighAudio) {
            self.stats.report(self.stream_type, "end");
        }""")
rtp += r'''
#[derive(Default)]
struct BmwRtpStats {
    prepared: u64, sent: u64, lost: u64, bytes: u64,
    max_gap_ms: u64, last_send: Option<std::time::Instant>,
    last_seq: Option<u16>, last_timestamp: Option<u32>,
    last_report: Option<std::time::Instant>,
    first_rtp: Option<(std::time::Instant,u32)>,
    batches:u64, multi_batches:u64, max_batch:usize, sequence_gaps:u64, timestamp_step_errors:u64,
}
impl BmwRtpStats {
    fn observe(&mut self, stream: StreamType, batch: &[&[u8]], sent: usize) {
        let now=std::time::Instant::now();
        self.batches+=1;
        self.max_batch=self.max_batch.max(batch.len());
        if batch.len()>1 {self.multi_batches+=1;}
        self.prepared+=batch.len() as u64;
        self.sent+=sent as u64;
        self.lost+=(batch.len()-sent) as u64;
        self.bytes+=batch.iter().take(sent).map(|p|p.len() as u64).sum::<u64>();
        if sent>0 {
            // RTP sequence and timestamp are in the clear fixed header.
            // Report only numeric header counters; no ciphertext or keys.
            for p in batch.iter().take(sent).filter(|p|p.len()>=12) {
                let seq=u16::from_be_bytes([p[2],p[3]]);
                let ts=u32::from_be_bytes([p[4],p[5],p[6],p[7]]);
                self.first_rtp.get_or_insert((now,ts));
                if let Some(previous)=self.last_seq {
                    if seq.wrapping_sub(previous)!=1 {self.sequence_gaps+=1;}
                    else if stream==StreamType::MainHighAudio && self.last_timestamp.is_some_and(|t|ts.wrapping_sub(t)!=1024) {
                        self.timestamp_step_errors+=1;
                    }
                }
                self.last_seq=Some(seq);self.last_timestamp=Some(ts);
            }
            if let Some(prev)=self.last_send { self.max_gap_ms=self.max_gap_ms.max(now.duration_since(prev).as_millis() as u64); }
            self.last_send=Some(now);
        }
        if self.last_report.is_none_or(|t|now.duration_since(t)>=std::time::Duration::from_secs(5)) {
            self.report(stream,"periodic");
            self.last_report=Some(now);
        }
    }
    fn report(&self, stream: StreamType, reason: &str) {
        log::info!("BMW TEST 23: RTP statistics stream={} reason={} prepared={} submitted={} not_submitted={} bytes={} max_submission_gap_ms={} last_sequence={:?} last_timestamp={:?}",
            stream as u8,reason,self.prepared,self.sent,self.lost,self.bytes,self.max_gap_ms,self.last_seq,self.last_timestamp);
        // Relative sender clock only. The receiver's sampleTime may have a
        // different epoch; never subtract it from a raw RTP timestamp.
        let span=self.first_rtp.zip(self.last_timestamp).zip(self.last_send).map(|(((at,ts),end),last)|
            (last.duration_since(at).as_millis() as u64,end.wrapping_sub(ts)));
        log::info!("BMW TEST 26: RTP pacing stream={} batches={} multi_batches={} max_batch={} sequence_gaps={} timestamp_step_errors={} sender_elapsed_ms_and_rtp_frames={:?}",
            stream as u8,self.batches,self.multi_batches,self.max_batch,self.sequence_gaps,self.timestamp_step_errors,span);
    }
}
'''
rtp_path.write_text(rtp)
print("TEST23: per-stream RTP submission counters")
