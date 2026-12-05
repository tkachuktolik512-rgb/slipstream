# TEST21 — single RECORD diagnostic
Baseline: TEST20B APK ac8e237753eb8487888106c540967367df4a7a60.
Reported vehicle logs show type 102 SETUP and subsequent RECORD acknowledged,
followed immediately by TCP loss and delayed head unit restart. This is temporal
correlation, not proof of cause. Change only the media negotiation sequence:
do not issue a second RECORD in an established session. Preserve the initial
RECORD, manual one-shot permission, modesChanged gate, accepted AltAudio,
fresh PCM/video, 100 ms latency, 44.1 kHz AAC-LC, spf 1024, 5 s SETUP timeout,
encryption, 30 s bound and no automatic reconnect. Open PCM gate after successful
SETUP and existing readiness check. Log first successful local UDP submission
for stream 102; it is not evidence that BMW received or decoded sound.
Regression tests preserve old sequence in explicit baseline cases. Four new
localhost cases invoke the live run entry point: success, rejection, no SETUP
response, missing feedback with delayed successful SETUP. Peer asserts one
RECORD, no media RTP before successful SETUP, and 86 captured AAC access units
on success; independently decode the new capture before packaging.
Expected 65 tests. Firmware compatibility and reboot prevention not established.
Stationary vehicle only. Stop on failure or reboot; no repeated attempts.
