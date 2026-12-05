# TEST24 separate PCM buffer experiment
Parent 9c42f82a1e09c58a22c52df3fa17c28551827101.
This branch does not change standard TEST24 or publish an APK.
Baseline: 48k stereo frames, 40ms prefill / 200ms cap.
Candidate: 200ms prefill / 300ms hard cap. Optional Cargo feature
pcm-buffer-experiment chooses the candidate. Default remains baseline.
No change to the resampler, 10ms tick, PCM packet limit, 102 SETUP
audioLatencyMs=100, RTP format or crypto. Drop oldest on overflow.
Deterministic tests exercise actual MediaAudio for both profiles using the
same modeled cadence and 80ms missing input interval; not the actual
TEST23 trace. Separate cap, flush, prefill and feature-selection checks.
Long-term drift, actual receiver clock behavior, perceptual latency and
hardware interruptions remain unverified. Run only these host tests with
and without feature; no APK. Compare standard TEST24 hardware results first.
