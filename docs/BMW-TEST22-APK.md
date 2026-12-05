# TEST22 — automatic continuous media
Base: successful hardware TEST21, commit 281b606ea20d4d0de844343bd983674c23e097c5.
User reported audible media and track name on BMW G31 NBT Evo. Previous logs
showed 30 seconds of receiver feedback before the intentionally bounded trial
ended. Absence of delayed head-unit reboot after that stop is not established.
Changes:
- Automatically consume one media request when the existing stable video
  (>=30 s), metadata/mode/tunnel proof, accepted AltAudio, fresh PCM and current
  resource eligibility checks all pass. No notification audio-trial button.
- Remove the 30 s playback deadline; stop on cancellation or transmitter EOF.
  Retain existing ownership/video readiness, manual disconnect and no automatic
  retry after failure. The first CarPlay connection uses the existing logic;
  this is not a change to the guard requiring manual reset after session end.
- After initial gate, lack of fresh PCM alone (pause) does not stop the session;
  the existing bridge supplies silence; no change to RTP format or queue.
- Preserve single RECORD, 100 ms, AAC-LC 44.1k stereo, spf 1024, ID/cipher,
  AltAudio, 1/4 amplitude cap, timeout and all other negotiation settings.
- Tests: automatic readiness and one-shot; pause after gate with live video;
  continuous actual localhost sender >32 s after initial capture, one RECORD,
  one SETUP, >1000 additional RTP packets, explicit cancellation. Existing
  legacy and single-RECORD regression cases and independent AAC decode retained.
  Expected 68 tests, not counted as passed until CI success.
- First trial on stationary BMW. Long-run stability, automatic resource claim,
  pause/resume and normal end/reconnect behavior are not yet hardware verified.
  Do not repeat if reboot or unexpected loss.
