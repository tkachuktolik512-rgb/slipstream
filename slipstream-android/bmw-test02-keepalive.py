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
print(f"BMW TEST 05 legacy screen keepalive and diagnostics applied to {REV}")
