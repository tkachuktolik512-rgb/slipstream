# Slipstream — BMW project context / передача контексту між чатами

Updated: 2026-12-04. This is a living engineering handoff, not a claim that the product is finished. Ukrainian is the preferred conversation language. Read this file before changing code, then verify the active branch, commit, CI and latest vehicle logs.

## Goal and constraints
- Android phone → Android Auto protocol → Slipstream bridge → wireless Apple CarPlay receiver in BMW. Target: BMW G31 NBT Evo ID6 (NBTevo_Y22292I, reported); Android test device Galaxy S26 Ultra. No root; do not make root or Shizuku a mandatory dependency without explicit agreement.
- Fullscreen stable video, input/control, real stereo music on vehicle speakers, predictable reconnection. Genuine iPhone reportedly connected successfully, so do not assume the head unit's normal CarPlay is broken.
- Earlier experimental sessions reportedly caused head unit restarts. Bench first; real-car diagnostics only while parked, manually triggered, fail closed; no automatic repeated experimental reconnect. Never mark audio as working on BMW until actually heard and corroborated by logs.
- Keep TEST 13B/17A and other historical branches intact. Work in separate test branches. Preserve working pairing, video and audio capture when changing downstream output. Do not merge experimental code into main automatically.

## Architecture and current evidence
Android Auto MEDIA (PCM 48 kHz, signed 16-bit stereo) → bounded PCM bridge/resampling → AAC-LC 44.1 kHz stereo → CarPlay MainHighAudio stream type 102/RTP → BMW.
Pair Setup/Verify, encrypted AirPlay, MainScreen video and partial iAP2 are reported working. End-to-end vehicle music is NOT confirmed. The AltAudio channel is distinct; close it before experimentally opening MainHighAudio. Use feedback independently of pending Audio SETUP, and do not transmit media until positive second RECORD and the local safety gate. Local ownership is not proof of remote ownership.

## Historical chronology
The first 13 tests are incompletely reconstructed from prior discussion; consult their exact branch commits and original logs before making causal claims. Branches exist for tests 01–17B including 09c, 10-check, 12b/c/d and 13b.
- TEST 03: reported Bluetooth/Wi-Fi, UDP keepalive, RTSP, timing, iAP2 tunnel and video working; BMW closed TCP 7000 at ~10 s, then 6030. Incomplete iAP2 initialization was a hypothesis, not proven.
- TEST 04: reported 14/14 sessions at 9.965–10.180 s; TCP closure preceded Android Wi-Fi loss by ~348 ms. iAP2 handshake observed, control session not confirmed. Do not assume Wi-Fi loss caused TCP termination.
- TEST 05–13: exact changes/results still need reconstruction from git and source logs. Do not invent missing history.
- TEST 13B: stable video baseline. 33 `subscribed playback metadata queued` entries (duplicate system log entries do not count twice). This means local enqueue, NOT BMW acknowledgment. `send_packet()` may return Ok while awaiting transport window. Inspect iap2_tunnel.rs and iap2.rs.
- TEST 14: real CatPlay transmitter with independent loopback receiver. Initial failure AF_ALG ctr(aes) init failed: Sys(1) in container, before audio SETUP. OpenSSL fallback, then force recompilation of patched library after stale build reuse. Final reported 59/59 checks; old scheduler received 0 feedback during delayed SETUP, patched received 2. AAC decode and rejected-SETUP guard passed. Laboratory only. https://github.com/tkachuktolik512-rgb/slipstream/actions/runs/47410663297
- TEST 15: manual notification action Test audio resource (parked only), >=30 s fresh video, one modesChanged, ~10 s planned shutdown, no channel 102. First attempt blocked locally after exiting CarPlay screen into MEDIA menu. Second attempt: 21:28:18.718 queued, 21:28:18.722 CSeq=140 RTSP OK, 21:28:22.357 local ControllerHas, 21:28:28.918 planned stop; 10 subsequent feedback replies; video ~30 FPS. User observed no radio/output change; music stayed on phone. RTSP response proves response to request, not audible switch or ownership. https://github.com/tkachuktolik512-rgb/slipstream/actions/runs/47413959035
- TEST 16: lab integration, reported 60/60 checks, 86 AAC access units captured, FFmpeg 44.1 kHz stereo and ~75.5 dB separation. No RTP when RECORD2 rejected. Synthetic PCM, not real Android Auto. https://github.com/tkachuktolik512-rgb/slipstream/actions/runs/47420752488
- TEST 17A: real Android Auto MEDIA advertised, PCM capture only; based on 13B, no new BMW 102 setup, no forced 10 s shutdown. Reported 3108 packets, 25.46 MB (decimal), 132.6 s PCM, 0 malformed packets, local ACK writes successful. Android expected route changed [2] → [25]; user confirmed music stopped on phone. This supports capture, NOT BMW audio. Peak amplitude on both channels and a screen-resource change were reported; inspect originals if relevant. https://github.com/tkachuktolik512-rgb/slipstream/actions/runs/47422927005
- TEST 17B: branch bmw-test-17b, version 0.6.1-bmw-test17b. Integrates real input path with guarded media worker, MainAudio request, AltAudio teardown, delayed 102 SETUP, parallel feedback, RECORD2, bounded buffer, manual one-shot output, 25% amplitude and 30 s limit (reported design; verify implementation). No vehicle test yet.

## Immediate next task: TEST 17B CI failure
Run: https://github.com/tkachuktolik512-rgb/slipstream/actions/runs/47429173382
First failed job: https://github.com/tkachuktolik512-rgb/slipstream/actions/runs/47429173382/job/145377642878
Verified GitHub job logs: 49 passed, 1 failed, exit 101. Failure:
`bmw_proxy_lab::bmw17b_runtime_worker_alt_teardown_then_real_pcm`
`libslipstream/src/bmw_proxy_lab.rs:278:14`
`loopback event timeout: Elapsed(())`
Existing TEST16 delayed setup and rejected RECORD2 tests passed in that run. TEST17B APK readiness is NOT established.
Verified current source: wait_until has a shared 4 s timeout and a generic panic; TEST17B calls it for screen_bytes > 256, output.fresh(), and audio_packets >= 86. Therefore the panic alone does NOT identify which predicate failed. Outer test timeout is 20 s. Test feeds synthetic PCM every 10 ms and freshness ticks; invokes actual bmw_media_output::run after request/granted; expects 1 AltAudio setup/teardown, 1 main audio setup, >=2 pending feedback, 2 RECORDs, then captures AAC.
Retry job 145384882031 was in progress at last check (Build upstream toolchain). Do not duplicate it. Check latest run and artifacts before modifying anything. 
If the retry fails: inspect full logs, identify the exact timed-out predicate with phase-specific diagnostics and worker error/early exit reporting; inspect bmw_media_output.rs and loopback peer. Distinguish scheduler/fixture timing from actual output failure. If timing budget is proven too short, adjust only the relevant test deadline with rationale and preserve all receive/ordering/safety assertions; do not remove tests or blindly increase timeouts. Re-run full tests and independent RTP/AAC decode, then Android assembly, safety markers, APK signature and upload. Even if retry passes, record the intermittent failure; a green rerun is not proof of root cause.
Do not test on real BMW until CI passes and signed APK exists. Keep runtime guard rails. If head unit restarts, stop the experiment rather than repeat.

## Evidence discipline and handoff
- Distinguish local queued → transport write → matching RTSP CSeq response → iAP2 ACK → remote application state → actual audible audio. Never collapse them.
- Mark findings as direct log/code evidence, reported historical observation, hypothesis, laboratory result or actual vehicle result.
- Record exact branch, commit, run/job IDs, APK artifact, input logs, expected/actual result, next action, and rollback before each handoff.
- User expects proactive engineering: investigate specific failures, make minimal justified changes, run regression checks. Do not stop at generic advice or indefinitely repeat the same build. Do not claim a build or change was made without tool confirmation.
- Update this document after meaningful test results, preferably on the project-context branch; do not interrupt an active build with documentation changes. No secrets, private logs or account details in this public repo.


## Latest handoff — TEST 17B vehicle result and TEST 18
- TEST17B bench fix commit d4e1ba7cce703445b5909367150bae24b21e8f9e: independent negotiation and AAC capture deadlines; GitHub run 47434241942 completed successfully.
- Vehicle report: after manual audio notification action screen disappeared, possible brief sound uncertain, NBT Evo reportedly rebooted. No confirmed audible music.
- Private log evidence (archive dated 2026-12-04 23:23, do not publish raw archive): 23:21:55.770 manual request accepted; 55.839 modesChanged RTSP OK; 55.965 AltAudio TEARDOWN ACK/drained; 55.968 MainHighAudio AAC-LC 44.1 kHz SETUP; 57.623 request/channel timeout and no automatic reconnect; 603 AA MEDIA packets, 4,939,776 bytes, no invalid packets or ACK failures, no forwarded packets. No successful 102 SETUP or RECORD2 evidence. Internal BMW reboot cause unknown.
- TEST18 branch bmw-test-18, commit 10ace928fed46e58cc9cbe3be017df57507590b7: intentionally isolate the acknowledged AltAudio teardown from new SETUP. After manual gated request and teardown, observe fresh video/PCM/control connection for 10 s, then planned stop without retry. No live 102 or media release. Existing actual AAC worker exercised on localhost only; additional assertions verify no SETUP/RECORD2/RTP during observation. Version 0.6.1-bmw-test18. CI push workflow configured; no run or APK confirmed at handoff. Do not install until successful CI and artifact. If TEST18 survives, consider further isolated negotiation experiments after reviewing logs. If it fails, do not repeat on car. This is a diagnostic, not an audio fix.
