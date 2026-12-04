# BMW TEST 12 — offline only

Base: bmw-test-10-check. No production transport, audio or UI changes. No Android APK in this branch's workflow.

## Captured regression (TEST 11, 2026-12-04)
- 15:16:31.252 initial modes accepted: main_audio ControllerHas.
- 15:16:31.269 MainHighAudio SETUP (AAC-LC 44.1 kHz stereo, Media, requested latency 100 ms, connection ID 0).
- 15:16:35.538 TCP 7000 EOF, 4.269 s after audio SETUP.
- No RECORD or accepted media SETUP before EOF; AA media packet count 0.
- BMW /info advertises MainHighAudio / Media, 44100 Hz, 16 bits, 2 channels, output latency 131000 us.
- User reported head-unit reboot. Ethernet DTCs do not establish internal cause.
- TEST 10 was subsequently reported working again.

## Proposed policy (not BMW protocol requirements)
One explicit request only after first RECORD, WiFi proof, acknowledged modes, fresh video and feedback, and 12 s stable session. Resource grant must precede any media SETUP. If AltAudio is open, close it before considering MainHighAudio; never open a second audio stream in this experiment. Require a valid SETUP response and second RECORD before allowing RTP. Stop on lost resource, disconnect, invalid response or timeout. No automatic retry.

The descriptor uses the real CatPlay StreamDescriptionAudio constructor. 131 ms is a candidate for lab comparison, not a confirmed network-buffer setting. A matching advertised audio format is necessary but does not establish receiver compatibility.

## Scope
Synthetic events only; the gate does not send actual RTSP, packets, or audio. These tests are a first stage, not a CarPlay receiver emulator or end-to-end validation. Remaining work: compare actual RTSP transaction serialization, reproduce concurrent feedback/video while SETUP is pending using an independent bench receiver, verify stream teardown semantics, clock/RTP control and timing. Do not apply experimental media to the car until this has been independently validated.

Reference: https://github.com/ezn24/DroidCar/blob/main/AGENTS.md#stream-setup-order
