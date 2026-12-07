# BMW TEST27 — exact nowplaying: foreground intent, media-latency experiment and passive telephony diagnostics

## Provenance
Base TEST26 REBUILD: efe12dd6222de4f08c0fbad5758e82527758bcd3.
Successful CI 47737001565, artifact 16025160497 (Slipstream-BMW-TEST26-REBUILD).
The original bmw-test-26 runs failed and had no successful APK. The only
verified successful TEST26 workflow matches the user's described diagnostic
markers; an installed-device APK SHA256 was not provided, so byte-for-byte
identity on the phone cannot be independently established.
The three December 7 raw ZIPs were not found in current attachments/library.
All TEST26 vehicle times/counts here are from the supplied specification,
not a new reading of those archives. Apple R32 tables 95-46/95-55 were
referenced by the user; no copy of that specification was supplied or verified.

## Independent commits
- 445c88a8664376c94bbd14d7deed0a15326e4c75: iAP2 passive diagnostics in
  iap2_tunnel.rs for 0x4154 StartCallStateUpdates and 0x4157
  StartCommunicationsUpdates. Every top-level parameter occurrence logged
  (index, numeric parameter ID, payload length excluding four-byte TLV header).
  Count is not hardcoded; duplicates preserved. IdentificationInformation
  parameter 7 (MESSAGES_RECEIVED_FROM_DEVICE) reports list parse validity and
  whether 0x4155 and 0x4158 are advertised by the accessory. No outgoing
  capabilities added or fabricated CallStateUpdate/CommunicationsUpdate.
  No payload/contact values or phone numbers logged by this new diagnostic.
  Synthetic 11/17-entry tests check wire roundtrip, ordering, duplicates,
  exact lengths and no replies; they are not BMW parameter IDs.
- c73d67793f3a4893768534082252c6e0be6540ed: only add exact nowplaying: to
  existing foreground allowlist, preserving absent and empty URLs, rejecting
  all other strings and no arbitrary URL launches. The BMW reported sequence
  (Speech, MainAudio Borrow, MainScreen Take, MainAudio Unborrow, Speech None,
  RequestUI nowplaying:) is replayed with synthetic permitted constraints
  because exact raw transaction fields unavailable. NativeOverlay guard,
  borrowed/Never, speech/call constraints, pending UI/audio and modesChanged
  ACK behavior unchanged. Existing fresh IDR/SPS/PPS and screen resume fixture
  retained. Actual iPhone nowplaying: packet trace not independently found;
  https://www.05vps.com/news/62_180401.html is an implementation note about
  opening media UI with this URL, not a primary protocol capture. User's BMW
  trace is the direct basis. The Android Auto media app is not opened by an
  unverified intent; the existing projection returns instead. No forced
  screen claim while native resources deny it.
- 34dc5daa68216ec3ee7216c2e80340dac34204b3: independent Rust feature
  bmw-media-latency-1000. Android Gradle property bmwMediaLatency1000 defaults
  true for TEST27, false restores 100ms with nowplaying and diagnostics
  retained. Native default without feature is 100. Only MainHighAudio SETUP
  latency changes to 1000. AltAudio 100, AAC-LC 44100 stereo, spf1024,
  PCM 9600/14400 frames (200/300ms), ring (50 codec packets), resampler,
  encoder, sender pacing, cipher and RECORD sequence unchanged.
  OCBM https://github.com/lvalen91/ocbm/blob/main/docs/carplay/06_AV_PIPELINE.md
  blob 125c353bdb0dde9740d9b04b36193009a09c8a5b documents real iPhone type102
  AAC-LC48k stereo spf1024 1000ms with catch-all advertised latency; BMW44.1k
  is different and actual receiver jitter behavior is unknown.
  Audited pinned CatPlay transmitter: clamps latency 32..2000, uses it for
  descriptor and StreamState; no player for output-only 102, RtpRecorder ring
  capacity is independent. Non-immediate teardown waits advertised latency
  +10ms by existing design, thus 1010ms rather than 110ms; this is expected
  drain behavior, not a change to live pacing or PCM buffering.
  Existing 100/150/200 bench cases remain; added 1000 bench using production
  entrypoint in experimental feature build, independent binary plist decoder,
  actual 101 descriptor assertion, live AAC RTP and independent FFmpeg check.
- cb1258d8e6a91e7e0f86688dbd1965775b4a06ad: AA diagnostics only. AapLink
  15s socket read timeout covers plaintext VERSION_RESPONSE as well as TLS
  and authenticated reads. Existing log "went quiet" is not specific enough
  to identify failure layer. Add phase, elapsed time, numeric read length,
  TCP connect elapsed and retry delay/generation. Recovery budget, Surface
  lifecycle, TLS engine, timeout and scheduling untouched. Existing budget
  counts failed/unstable sessions, exponential delays 4/8s, stable video
  >=30s resets count. Exhaustion stops automatic dialling for that generation.
  Later connection may have resulted from source switch/server restart; not
  provable without raw logs. Do not weaken TLS or add parallel sessions.

## Limits
Reported TEST26 zero under/overflow, sender sequence/timestamp gaps, missed
ticks and sink-full counts; local UDP submission is not actual receiver
delivery. 1000ms is an experimental receiver latency request, not guaranteed
audio fix, and can add audible delay/AV mismatch. Native speech remains
separate. No Siri/Gemini, microphone, contacts, new Android call-state
permission or phone audio route implemented. Call-state subscription does
not prove actual call duration, and no fabricated updates sent. Exact 28
requested parameter occurrences must be recovered in TEST27 vehicle logs.
CI retains all prior Rust/TLS/AAC/RTCP checks and invokes Android unit-test
task; no device instrumentation/real Head Unit Server test available.
APK artifact includes build-info with exact commit, profiles and APK SHA256.
