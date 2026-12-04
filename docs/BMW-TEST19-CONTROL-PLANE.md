# TEST19 control-plane investigation

## Evidence provenance
The following TEST17B timeline is reconstructed from previous analysis of slipstream-logs-20261204-232355.zip; the raw archive was not available for fresh inspection in this session. It is not a new packet capture:
- 23:21:55.965: AltAudio teardown confirmed.
- 23:21:55.968: MainHighAudio SETUP sent.
- 23:21:57.255: video heartbeat 29.7 fps.
- 23:21:57.623: request/channel timeout (1.655 s after SETUP).
- 23:21:58.022: Wi-Fi disconnected.
- Second RECORD and stream 102 RTP delivery were not reached in the previous analysis. No successful BMW audio playback established.

This places investigation before media payload. The internal BMW reboot cause remains unknown. Local AAC/RTP decoding success is not network delivery evidence.

## Source comparison
Pinned fork: cfraz89/catplay@0f3262c2d17c9581ed2bea422d30e938ee25deab.
Reference: catplay-labs/catplay@df4719140de7b59a0071f5b9cd36188b07d34a58.

- carplay_tx/transmitter_impl.rs: examined do_setup_audio and do_record. Request constructor arguments match between versions; both await the SETUP response before finish_tx; upstream additionally checks returned stream type against the requested stream. This check is after response, so cannot by itself fix absence of response. Neither comparison establishes identical serialized wire requests.
- carplay_tx/teardown_task.rs and stream_state.rs are byte-identical across the two commits (blob SHAs 7b063734490bd261b0060f9a0edde6083f8469da and d8a56e9920feff35de1276306e3d070f7e3c6961).
- MainAudio and MainHighAudio share a state slot; AltAudio has a separate slot. No inherent requirement to close AltAudio before opening MainHighAudio in these inspected state structures. BMW behavior not yet established.
- c2a/catplay_c2a/src/audiov2/audio_proxy.rs: upstream open_audio maps incoming MainHighAudio to outgoing MainAudio and converts to PCM for the car. This is the wired adapter architecture; working sound reports are not proof that direct wireless stream 102 works on NBT Evo. The subsequent 75ms condition also checks MainHighAudio after it has already been remapped, so do not adopt that latency branch as evidence.
- rtp/record/rtp_session_tx.rs differs materially (134 lines in fork vs 402 upstream). Upstream has explicit start/transport and wake/drain tests; the old fork lacks the separate rtp_tx_pacer.rs. These are relevant once SETUP succeeds, but do not explain a missing SETUP response on their own.

## Next bench work
1. Inspect StreamDescriptionAudio serialization, including stream type, codec bits, media role, port, latency, encryption and connection ID. Compare actual serialized requests, not only Rust call sites.
2. Recover original TEST17B archive for full request/response/CSeq and state timeline. Do not equate the local bench RTP capture with a wireless BMW capture.
3. Identify an independent *wireless transmitter* using stream 102, or use a genuine iPhone trace when public evidence is insufficient. Verify BMW-advertised capabilities before even considering an alternate stream 100 route.
4. Create external-evidence-based fixtures covering response stream identity, AltAudio coexistence, and SETUP timeout without RECORD/media; distinguish known facts from proposed safety policy.
5. Keep TEST18 production isolation and one-shot guard unchanged. No APK, no vehicle test in this research step.

## References
https://github.com/catplay-labs/catplay/blob/df4719140de7b59a0071f5b9cd36188b07d34a58/c2a/catplay_c2a/src/audiov2/audio_proxy.rs
https://github.com/catplay-labs/catplay/blob/df4719140de7b59a0071f5b9cd36188b07d34a58/carplay/catplay_carplay/src/carplay_tx/transmitter_impl.rs
https://github.com/cfraz89/catplay/blob/0f3262c2d17c9581ed2bea422d30e938ee25deab/carplay/catplay_carplay/src/carplay_tx/transmitter_impl.rs

No production implementation copied or changed. No new tests executed in this commit.
