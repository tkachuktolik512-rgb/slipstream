# BMW TEST 19 — CatPlay audio comparison (bench only)

Baseline: successful TEST18 CI run 47440757050, commit 10ace928fed46e58cc9cbe3be017df57507590b7.
A successful CI run is not a successful BMW vehicle test. Do not install TEST18 or TEST19 on the vehicle without separate approval.

## Verified source comparison
- Slipstream already imports catplay_carplay (tx), catplay_hap and catplay_util from cfraz89/catplay. Cargo.lock pins 0f3262c2d17c9581ed2bea422d30e938ee25deab (2026-11-30).
- Compared with upstream fix 7f5847ed11c1f75cc3ed6364088feb74996d5a6f, the pinned fork is 15 commits ahead and 88 behind, common ancestor b5920761801ccb99335b7c1604cf4acf88ff2e92. Do not blindly switch the dependency: fork-specific changes may be required.
- Upstream v0.23.0..v0.25.0 changes include AltAudio capability filtering (16/24 kHz) and additional Opus mono offers. This is a receiver/proxy negotiation fix for MHI2, not proof of a BMW wireless transmitter fix.
- Upstream master has carplay/catplay_carplay/src/rtp/record/rtp_tx_pacer.rs; the pinned fork does not have that file. Compare implementations and their applicability to stream 102 before making changes.
- Neither repository's GitHub metadata identifies a license; no top-level LICENSE file was present in the inspected CatPlay root. Do not copy upstream source verbatim or switch dependencies until permission/license terms are established. Independently implement protocol behavior from observations and permitted references.

## Slipstream-specific observations
- libslipstream/src/airplay.rs: BMW path initially opens AltAudio, does not take MainAudio at session start, later closes AltAudio after a manual grant and drains teardown. TEST18 then observes for 10 seconds and does not request stream 102.
- bmw_test_audio_choice iterates advertised formats; the MainHighAudio eligibility check specifically requires AAC-LC stereo at 44.1 kHz, Media. Do not substitute 48 kHz unless BMW advertises it.
- libslipstream/src/media_audio.rs: input 48 kHz PCM stereo, output 44.1 kHz, 40 ms priming, 200 ms bounded queue. libslipstream/src/bmw_media_output.rs retains the previous TEST17B setup/record routine but TEST18 calls observation only.
- Existing RTP encode/decode regression verifies local data, not BMW accepting the control-plane request. Investigate SETUP response/timeout and ownership changes independently of packet pacing. A crash before any stream 102 payload cannot be explained solely by its payload pacing.

## External evidence
- https://github.com/catplay-labs/catplay/issues/33 — real MHI2Q reports: combined pacing, stale backlog avoidance, matched sample rate and audio isolation helped. Rate changes alone did not resolve initial stutter. Wired PCM output versus wireless AAC must be distinguished.
- https://github.com/catplay-labs/catplay/commit/7f5847ed11c1f75cc3ed6364088feb74996d5a6f
- https://github.com/catplay-labs/catplay/blob/master/carplay/catplay_carplay/src/rtp/record/rtp_tx_pacer.rs
- https://developer.apple.com/videos/play/wwdc2016/723/

## Next acceptance gates (not yet run)
1. Compare pinned fork and upstream transmitter SETUP/RECORD/TEARDOWN, state/ownership, audio format and transport parameters, error behavior, and pacing. Record exact differences and identify wireless-specific behavior.
2. Use real TEST17B captures (redact identifiers) to reconstruct event order. Establish whether stream 102 SETUP response was received and whether any stream 102 packets actually left the phone before session failure. Do not infer BMW reboot cause from a successful local RTP decode.
3. Build independent fixture tests using external documented capabilities and observed BMW negotiation; cover concurrent AltAudio/main resource handling, advertised-format selection, timeout and disconnect, duplicate commands, bounded queue/backlog, cadence and RTP timestamps. Mark any unknown BMW requirements explicitly.
4. Keep current production path disabled for new audio experiments. Preserve video, input, non-root operation and one-shot safety guards. No APK assembly/upload or vehicle deployment in TEST19 research CI.
5. Review test evidence and residual uncertainty before any controlled parked-vehicle trial. Real BMW interoperability cannot be proved by CI alone.

No production code or dependency changed in this research commit.
