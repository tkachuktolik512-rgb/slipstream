# TEST19C — manual retained-AltAudio diagnostic APK

Baseline: TEST19B run 47525870575, 59 passed / 0 failed, including retained AltAudio success and failure scenarios. Bench peer is synthetic; it does not establish BMW interoperability. No change to CatPlay dependency.

This branch replaces the TEST18 teardown-only live worker with the already tested media worker, retaining the AltAudio guard until the trial exits. Requires explicit manual request, prior stable video and PCM, matching advertised media format, accepted AltAudio, local resource constraints and successful modesChanged RTSP response. Acknowledgment is not independent proof of BMW audio resource ownership. No PCM release until SETUP and second RECORD succeed. Existing 30-second bounded audio trial, volume cap, stop and one-shot reconnect protection preserved. A failure can still trigger BMW firmware reboot; the root cause of TEST17B is unknown.

Strengthen bench with actual live AltAudio silence recorder and observe concurrent RTP, including failure cases. Tests and independent ffmpeg decode are required before APK assembly. The APK is a diagnostic artifact, not a production release. Parked vehicle only; never retry after a reboot, stop and export logs. Do not use while driving. Android versionCode 25/versionName 0.6.1-bmw-test19c.
