# TEST20B diagnostic APK
Source baseline c8b9c77cca59c26e122081026c56ec48f573bad8; bench run 47538274249
passed 61/61 tests and independently decoded actual local SETUP bplist.
Keep TEST19C live control flow unchanged. Only behavioral changes since TEST19C:
independent 5 s SETUP deadline after auxiliary feedback timeout (no feedback
retry on timeout), and encoder-derived spf=1024 for MainHighAudio AAC-LC 44.1k.
No change to latency 100ms, stream ID, second RECORD, encryption, or video.
Retain existing manual one-shot, resource and PCM readiness gates, AltAudio,
volume cap and bounded 30s trial. No automatic reconnect.
This is not a production release. Prior hardware trials caused head unit
reboots of unknown cause. There is no assurance that these changes prevent
a reboot; use only in a stationary vehicle, stop and export logs on failure.
Do not repeat a trial after a reboot. Bench is not evidence of BMW acceptance.
CI re-runs native regression, independent plist decode, AAC decode, APK
assembly, packaged native markers for both new patches, UI marker and
signature verification before publishing the diagnostic artifact.
Version 0.6.1-bmw-test20b, code 26.
