#!/usr/bin/env python3
"""BMW TEST 03: guarded CatPlay diagnostics, retaining the TEST 02 interval."""
import os
import subprocess
from pathlib import Path

REV = "0f3262c2d17c9581ed2bea422d30e938ee25deab"
REL = "carplay/catplay_carplay/src"
root = Path(os.environ["CARGO_HOME"]) / "git" / "checkouts"
matches = []
for checkout in root.glob("catplay-*/*"):
    if not (checkout / REL / "keep_alive/keep_alive_client.rs").is_file():
        continue
    rev = subprocess.check_output(
        ["git", "-C", str(checkout), "rev-parse", "HEAD"], text=True
    ).strip()
    if rev == REV:
        matches.append(checkout / REL)
if len(matches) != 1:
    raise SystemExit(f"Expected one CatPlay checkout at {REV}; got {matches!r}")
base = matches[0]

def patch(rel, pairs):
    path = base / rel
    source = path.read_text()
    for old, new in pairs:
        if source.count(old) != 1:
            raise SystemExit(f"Unexpected CatPlay implementation: {rel}: {old!r}")
        source = source.replace(old, new)
    path.write_text(source)
    print(f"Patched {rel}")

patch("keep_alive/keep_alive_client.rs", [
    ("const PING_INTERVAL: Duration = Duration::from_millis(10000);",
     "const PING_INTERVAL: Duration = Duration::from_millis(3000);"),
    ('Ok(_) => {\n            }',
     'Ok(_) => {\n                log::info!("BMW TEST 03 UDP ping sent");\n            }'),
    ('debug!("Failed to send keep alive ping: {err:?}");',
     'log::warn!("BMW TEST 03 UDP ping failed: {err:?}");'),
    ('self.start.replace(Instant::now());',
     'self.start.replace(Instant::now());\n        log::info!("BMW TEST 03 UDP keepalive connected to {peer}");'),
    ('self.send_ping(peer);\n            }',
     'self.send_ping(peer);\n            } else {\n                log::warn!("BMW TEST 03 UDP ping skipped: no peer");\n            }'),
])
patch("carplay_tx/transmitter_impl.rs", [
    ('debug!("Sending /feedback");',
     'info!("BMW TEST 03 RTSP feedback request");'),
    ('Ok(None) => trace!("Received /feedback without payload"),',
     'Ok(None) => info!("BMW TEST 03 RTSP feedback OK (empty)"),'),
    ('Ok(Some(payload)) => self.handle_feedback_payload(payload),',
     'Ok(Some(payload)) => {\n                info!("BMW TEST 03 RTSP feedback OK (payload)");\n                self.handle_feedback_payload(payload);\n            },'),
    ('if self.is_idle().await {\n            return Ok(());\n        }',
     'if self.is_idle().await {\n            info!("BMW TEST 03 RTSP feedback skipped: idle");\n            return Ok(());\n        }'),
])
patch("clock/timing_server.rs", [
    ('let _ = sink.send(&resp);',
     'match sink.send(&resp) {\n                Ok(_) => log::info!("BMW TEST 03 timing reply sent"),\n                Err(err) => log::warn!("BMW TEST 03 timing reply failed: {err:?}"),\n            }'),
])
patch("carplay_tx/transmitter.rs", [
    ('let mut keep_alive_ip = peer_ip;',
     'info!("BMW TEST 03 negotiated UDP ports: timing={} keepalive={:?}", resp.timing_port, resp.keep_alive_port);\n        let mut keep_alive_ip = peer_ip;'),
])
patch("screen/tx/screen_tx_session.rs", [
    ('sink.write(ScreenFrame::keep_alive_with_stats(&stats))?;',
     'sink.write(ScreenFrame::keep_alive())?;\n            log::info!("BMW TEST 04 legacy screen keepalive queued: {} frames", stats.sent_frames_avg);'),
])
patch("screen/tx/screen_tx_session.rs", [
    ('warn!("Flushing video frame pts={:?} keyframe={}", frame.pts, frame.is_known_keyframe());',
     'debug!("Flushing video frame pts={:?} keyframe={}", frame.pts, frame.is_known_keyframe());'),
    ('debug!("Writing AVCC config now");',
     'log::info!("BMW TEST 05 writing AVCC config");'),
])
patch("screen/tx/screen_tx_session.rs", [
    ("    keep_alive_interval: Duration,\n    last_keepalive: Instant,",
     "    keep_alive_interval: Duration,\n    keep_alive_stats: bool,\n    last_keepalive: Instant,"),
    ("            keep_alive_interval,\n            last_keepalive: Instant::now(),",
     "            keep_alive_interval,\n            keep_alive_stats: true,\n            last_keepalive: Instant::now(),"),
    ("    fn close(&mut self) {",
     "    pub fn set_keep_alive_stats(&mut self, enabled: bool) {\n        self.keep_alive_stats = enabled;\n    }\n\n    fn close(&mut self) {"),
    ("sink.write(ScreenFrame::keep_alive())?;\n            log::info!(\"BMW TEST 04 legacy screen keepalive queued: {} frames\", stats.sent_frames_avg);",
     "if self.keep_alive_stats {\n                sink.write(ScreenFrame::keep_alive_with_stats(&stats))?;\n                log::info!(\"BMW TEST 07 screen stats keepalive queued: {} frames\", stats.sent_frames_avg);\n            } else {\n                sink.write(ScreenFrame::keep_alive())?;\n                log::info!(\"BMW TEST 04 legacy screen keepalive queued: {} frames\", stats.sent_frames_avg);\n            }"),
])
patch("carplay_tx/transmitter_impl.rs", [
    ("let (session, sink) = ScreenTransmitSession::new(",
     "let (mut session, sink) = ScreenTransmitSession::new("),
    ("        let display_uuid = display.uuid.clone();",
     "        let display_uuid = display.uuid.clone();\n        let stats = self.streams.info.as_ref().map(|info| info.keep_alive_send_stats_as_body).unwrap_or(true);\n        session.set_keep_alive_stats(stats);\n        info!(\"BMW TEST 07 screen keepalive stats advertised: {stats}\");"),
    ("            player_pair,\n        )\n        .unwrap();",
     "            player_pair,\n        )?;"),
])
patch("rtp/record/rtp_session_tx.rs", [
    ("    recorder_sink: Option<AudioRecorderBox<E::Sample>>,",
     "    recorder_sink: Option<AudioRecorderBox<E::Sample>>,\n    sent_packets: u64,"),
    ("            recorder_sink: Some(recoder),",
     "            recorder_sink: Some(recoder),\n            sent_packets: 0,"),
    ("            let ret = recorder.drain(move |batch| {",
     "            let sent_packets = &mut self.sent_packets;\n            let ret = recorder.drain(move |batch| {"),
    ("                    Ok(n) if n < packets_prepared => warn!(\"Lost some outgoing RTP packets from batch: sent {n}/{packets_prepared}\"),\n                    Err(err) => warn!(\"Lost outgoing RTP packets due to UDP error: {err}\"),\n                    _ => trace!(\"Sent {packets_prepared} RTP packets\"),",
     "                    Ok(n) => {\n                        if n < packets_prepared {\n                            warn!(\"Lost some outgoing RTP packets from batch: sent {n}/{packets_prepared}\");\n                        }\n                        let previous = *sent_packets;\n                        *sent_packets += n as u64;\n                        if n > 0 && (previous == 0 || previous / 128 != *sent_packets / 128) {\n                            log::info!(\"BMW TEST 07 RTP audio packets sent: {}\", *sent_packets);\n                        }\n                    }\n                    Err(err) => warn!(\"Lost outgoing RTP packets due to UDP error: {err}\"),"),
])
print(f"BMW TEST 07 negotiated keepalive and RTP diagnostics applied to {REV}")
