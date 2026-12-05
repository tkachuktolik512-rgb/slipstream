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
