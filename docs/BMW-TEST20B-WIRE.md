# TEST20B — descriptor candidate and wire inspection
TEST20 run 47536768953 completed with 61/61 tests; independent SETUP deadline
5.002613284s, successful RTP after a missing feedback response.
Public independent OCBM documentation (06_AV_PIPELINE.md section 10.1)
reports iPhone type 102 AAC-LC 48k stereo, spf 1024, latency 1000ms.
That receiver advertised catch-all zero audio latencies; the document explicitly
does not establish the value for a receiver with stock per-type latencies.
The 44.1k format in BMW is not verified by that capture. Do not change codec or
latency based on it. Instead test one candidate: set spf from the actual
encoder frames_per_packet for AAC-LC 44.1k MainHighAudio only. Existing 100ms
latency stays unchanged. Actual localhost RTSP peer captures outgoing binary
plist; independent Python parser verifies field values and types. Existing 61
tests assert RTP timestamp increments of 1024, and retain failure cases.
No APK, no hardware test, no claim of BMW compatibility. This is a separate
research branch, not merged into production. Next real evidence should be a
BMW head-unit diagnostic or an authentic iPhone/BMW session capture, not merely
another successful local test. OCBM source:
https://github.com/lvalen91/ocbm/blob/main/docs/carplay/06_AV_PIPELINE.md
