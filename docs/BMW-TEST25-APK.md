# BMW TEST25 — startup, buffering, video resource recovery

Base TEST24: 9c42f82a1e09c58a22c52df3fa17c28551827101.
Control TEST23: 448129e6442b42e0586d44c34a9e45fbb0845587.
Buffer source: a35f7c51065b6e857f02ee9f28395aefc018a338 (CI 47569548120 succeeded).
The two raw Dec 6 ZIPs were not accessible in this conversation; times and counts are from the supplied technical specification, not a fresh raw-log examination.

## Independent commits
- Buffer: 6207fd2a6d37d61886aa15a4c0a25d5722f1a1ae. Reuse BufferProfile from bench. Runtime APK explicitly builds with pcm-buffer-experiment: prefill 9600 stereo frames (200ms), max 14400 (300ms), packet limit unchanged 9600 frames. Build property pcmBufferExperiment=false selects old 40/200ms. Both host profiles tested by CI. Overflow drops oldest; underrun reprimes. No change to resampling, gain, interval, 100ms SETUP latency or encoder.
- Startup: 187ee82b3c706614d2c80f4e8d6b9b61de07a667. Require actual queued video over 2s with gaps <=500ms, AltAudio accepted and gate open +300ms, tunnel proof and modes acknowledgment; fresh PCM/resource gates retained. Metadata independently released. Video readiness invalidates on yield/backpressure/push failure and recovers after recent successes. Historical dropped_full is statistical only. 2–5s is target after gates, not guarantee; iAP2 and RTSP delays may dominate.
- Video/resources: ae89d721a8cc6a324177b5601d5cc1aae3abd775. Keep committed state distinct from pending local UI/audio candidates; valid receiver transactions supersede pending grants. On yield drop only unsent video ops; after lawful return drain stale source frames, request fresh configured IDR, reset PTS, reuse existing screen socket. Borrow → Take → repeated Take is not a return. No forced screen claim, no camera bypass, no new RECORD or Screen SETUP. Explicit permitted RequestUI (no URL) may request ownership; rejection/timeout preserves previous state. If BMW never releases/requests UI, video remains intentionally yielded. Need actual trace of return to find why no return occurred. Native speech/call mute and unsupported RequestSiri from TEST24 retained. AA focus LOSS flushes stale PCM without PLAY injection.
- Diagnostics/build: version 0.6.1-bmw-test25. Existing AA TLS engine/recovery unchanged; source open/close/generation/surface logs distinguish user actions. No full Android instrumentation environment: real JSSE concurrency, native Android JNI unit tests and Kotlin compilation; full AA mode switch / Surface lifecycle still hardware validation. Existing source-switch cleanup audited, not rewritten. Export filters settings/system logs and obvious secrets; not a guarantee of anonymization.

## Tests and limits
Synthetic 100ms gap and burst cadence, bounded cap, flush/reprime, both profiles;
startup policy tests, actual CatPlay resource manager sequences and existing
real localhost AAC/RTP worker including resumed screen on existing socket.
The fixture is not a complete BMW event-channel emulator, and startup policy
test does not measure end-to-end startup on BMW. TLS host regression unchanged.
CI must pass both Rust profiles, JNI tests, wire plist verification, independent
AAC decode, APK compile/signature and artifact checks. Scheduler logs estimated
missed ticks, max gap, sink-full ticks; PCM/RTP counters retained. The resampler
has integer 480:441 block phase alignment (10ms exact); it is linear, not an
anti-aliasing filter, and clock drift/pacing under actual load remain unproven.
No new audio codecs, mic, voice assistant, telephony, root or Shizuku changes.
No arbitrary PLAY on focus change. 55s source switch is user action per spec.
All hardware success claims require parked BMW verification. No RECORD2 in
production; historical test-only second_record comparison remains.
