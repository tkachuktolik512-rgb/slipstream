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
                feedback_client.feedback_payload().await?;
                info!("BMW TEST14: feedback completed during pending audio SETUP");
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
path.write_text(src.replace(old,new))
print("TEST14: isolated pending SETUP feedback patch applied; experimental")
