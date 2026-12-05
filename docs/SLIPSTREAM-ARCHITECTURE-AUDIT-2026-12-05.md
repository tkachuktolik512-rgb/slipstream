# Slipstream — architecture and protocol audit (2026-12-05)

Status: read-only audit of TEST20B, with verification of the already-built TEST21.
No production behavior changes or new APK are authorized by this audit.
Goal: capability-driven wireless CarPlay compatibility on Android without root,
not indiscriminate retries or speculative parameter changes. No-root does not
mean all Android devices grant the same capture/transport privileges.

## 1. Baselines and evidence

- TEST20B APK: ac8e237753eb8487888106c540967367df4a7a60, CI run 47543034212.
- Pinned CatPlay fork: cfraz89/catplay, 0f3262c2d17c9581ed2bea422d30e938ee25deab.
  Audit includes the build-time patches in bmw-test02-keepalive.py,
  bmw-test14-feedback.py and bmw-test14-host-crypto.py, not just unpatched upstream.
- BMW G31 NBT Evo, receiver sourceVersion 280.33.8, Samsung S26 Ultra.
- User-supplied TEST20B ZIP slipstream-logs-20261205-180535.zip:
  inspected original slipstream.log and slipstream.log.1. Do not commit raw
  logs, identifiers, private data, or session secrets.
- Third accepted request, local time:
  18:04:45.543 accepted manual request;
  18:04:45.731 modesChanged queued;
  18:04:45.986 modesChanged RTSP OK (CSeq 305);
  18:04:45.989 feedback OK for AltAudio, sampleTime present;
  18:04:45.991 outgoing 102 SETUP;
  18:04:46.041 matching 102 response, dataPort 6000, controlPort 6011,
  connection ID 0, sampleTime/timestamp absent;
  18:04:46.042 accessory IApSendMessage;
  18:04:46.043 SETUP/UDP preparation complete, PCM still gated;
  18:04:46.047 RECORD2 ACK and PCM gate opened;
  18:04:46.048 control TCP EOF;
  18:04:46.049 native session ended;
  18:04:46.117 AA summary: 861 packets, 7053312 bytes, 3214013 nonzero
  samples, forwarded=0, ackFailures=0.
  Accepted request to EOF 505 ms; SETUP RTT 50 ms; RECORD2 log to EOF 1 ms.
  This is application log ordering, not a synchronized packet capture of
  the receiver or proof that RECORD2 caused the EOF. The user video showed
  a delayed reboot roughly 29 s after the accepted request; a receiver
  watchdog is plausible but not diagnosed. CD0600/E1C603 are link events,
  not proof of an internal watchdog or threat detection.

The source is Android Auto MEDIA PCM, not proof of unrestricted generic
Android system audio capture. The native bridge accepted no forwarded music
packets in the third attempt. AltAudio RTP and its feedback were working.
No evidence of decoded 102 music at BMW.

## 2. Observed capability matrix (original decoded /info log)

| Type | Role | Output | Output latency us | Input |
|---|---|---|---:|---|
| 100 | default | AAC-ELD mono 16/24 kHz | 151000/140000 | same codecs |
| 100 | telephony | AAC-ELD mono 16/24 kHz | 201000/190000 | same codecs |
| 100 | speechRecognition | AAC-ELD mono 24 kHz | 190000 | same codec |
| 100 | alert | AAC-ELD stereo 44.1 kHz | 50000 | absent |
| 101 | default | AAC-ELD stereo 44.1 kHz | 131000 | absent |
| 102 | media | AAC-LC stereo 44.1 kHz | 131000 | absent |

keepAliveSendStatsAsBody=true. The log describes parsed entries, not a
raw complete plist. Type 102 media bitmap 0x00400000, spf 1024, output
only, 100 ms requested audioLatencyMs, connection ID 0 are the TEST20B
candidate. Do not infer permission for 48 kHz media or PCM on type 100
from a different car. Output latency 131 ms is not necessarily the
requested network/jitter-buffer target. Frame duration 1024/44100 s
(~23.22 ms per channel). Connection ID 0 was accepted for both 101 and 102.
It is not proof of the required cipher or of unique-ID support.

## 3. Mapping current implementation to target modules

| Target responsibility | Existing code | Gap |
|---|---|---|
| CapabilityManager | CatPlay msg/info.rs, AirPlayTransmitterProxy.info_cached, airplay.rs, bmw_audio_policy.rs | Typed parser already has features/status/display/audio/latency fields; explicit media policy is narrow; missing normalized snapshot and provenance, unknown field preservation. |
| CompatibilityManager | airplay.rs legacy_bmw manufacturer/model checks; Android Profiles.kt | User preferences are not a protocol capability profile; manufacturer OR model is too broad. Need fingerprint + proven rules, unknown state explicit. |
| SessionManager | carplay_init.rs, carplay_ctrl.rs, airplay.rs, carplay_peripheral.rs, Session.kt | Session phases spread over tasks/tokens; no one authoritative transition ledger. |
| ResourceManager | CatPlay ResourceController, airplay.rs handle_accessory_commands, bmw_resource_lab.rs | Local candidate installed and published before modesChanged response; track pending/committed/revoked with generation and serialize reconciliation. |
| StreamManager | CatPlay transmitter_impl/proxy, stream state, bmw_media_output.rs | 102 worker fixed parameters; explicit activation policy and robust cancellation/teardown needed. |
| AudioCapture | aa/AaSession.kt, JNI via ScreenStream/Native | AA PCM path observed; generic playback capture is a separate capability; restore routing on every exit. |
| AudioEncoder | media_audio.rs, build-patched CatPlay FDK AAC encoder | 48 -> 44.1 conversion and bounded queue exist; verify production counters and output frame sizes, other formats only after negotiation. |
| AudioTransport | pinned CatPlay rtp/record, cipher, build-patched RTCP | Local AAC/RTP verified, actual receiver progress not; RTCP currently passive recognition, no active sync/retransmit proven. |
| HeartbeatManager | CatPlay keep_alive, timing_server, screen keepalive and feedback patches | UDP and screen work independently in part; transmitter callback can block reconcile/event delivery during SETUP. |
| RecoveryManager | output stop, guard teardown, video loop, SlipstreamService.kt manual retry guard | Current trial ends entire CarPlay session on failure or 30 s bound. Verify cancellation of queued work and restoration on all exits. |
| DiagnosticLogger | logcat.rs, LogBundle.kt, AaLog.kt and native traces | Millisecond logcat exists; incomplete CSeq/phase counters; export filter is insufficient for guaranteed privacy. |

Do not replace working Bluetooth, iAP2, Wi-Fi, display, input, or capture
components in a single rewrite. Refactor with regression fixtures and maintain
the TEST20B and TEST21 baselines.

## 4. Specific code findings and proposed checks

P0 — failure isolation:
1. TEST20B receives valid 102 response and immediately issues RECORD2.
   Peer EOF follows ACK. Compare one RECORD vs two with exact same descriptor,
   resource state, timing and codec. This is the best first discriminating
   experiment, not a protocol-wide conclusion. CarDeck reports second RECORD
   necessary in its Audi/type 100 PCM case.
2. bmw_media_output.rs sets output.started after opening a local PCM gate,
   not after a UDP send. Split SETUP_ACCEPTED, TRANSPORT_READY, PCM_GATE_OPEN,
   FIRST_RTP_SUBMITTED and RECEIVER_PROGRESS; audible playback requires user or
   receiver confirmation. TEST21 adds local first-UDP instrumentation only.
3. The pinned proxy task awaits an entire queued callback before forwarding
   accessory commands and continuing reconcile. The TEST20 patch allows
   bounded feedback while SETUP is pending, but does not prove independent
   event processing. Test concurrent ChangeModes (including revocation), EOF,
   feedback and SETUP with deliberately delayed response; no PCM on stale grant.
   Separate queued request cancellation from the caller timeout; ensure no
   abandoned request creates an orphaned stream. Underlying normal RTSP response
   map matches CSeq; that alone does not ensure high-level task independence.
4. SETUP response validation exists in bmw-test02-keepalive.py: stream type,
   nonzero dataPort and no zero controlPort. Extend with unambiguous response,
   expected stream ID according to profile, correct cipher, current session
   generation and explicit transport readiness. Do not invent missing fields.
5. Audio control parser installed by TEST09B recognizes timing/sync/retransmit
   and conventional SR/RR, but does not reply or send active synchronization.
   Feedback payload is logged, not used to drive a per-stream playback clock.
   The original sender has commented-out feedback drift registration.
   Examine authentic compatible traces before changing this. No modern buffered
   TCP mode inferred merely from legacy type 102.
6. In resource handling, modes = next and mode_state_tx.send_replace occur
   before modesChanged RTSP response. A 200 OK is a transport-level ACK;
   Apple describes controller-side resource arbitration and state notification.
   Do not require an invented second grant message. Maintain pending state and
   reconcile actual ChangeModes transactions while waiting; reject obsolete
   ACK/generation, correctly yield for native audio/phone/navigation/reverse.
   Current code checks freshness and modes, but has no explicit transaction
   generation. Prove ordering in tests, not by extra vehicle commands.

P1 — compatibility and diagnostics:
7. bmw_test_audio_choice treats missing role as a wildcard and searches
   Default/Media/Compatibility. bmw_audio_policy::legacy_media_supported
   correctly requires explicit stream/role/output bits for the 102 candidate.
   Retain strict behavior, distinguish missing/unsupported/advertised/verified,
   and use documented wildcard semantics only if established.
8. Current 102 worker fixes 100 ms latency and format. Build an immutable
   session plan from capability + encoder support + evidence-backed profile.
   Do not copy 1000 ms from another receiver until isolated comparison; do not
   change stream ID independently of encryption negotiation.
9. Encoder is primed using silence and configured for raw AAC; host tests
   reconstruct ADTS only for FFmpeg decode. RTP recorder uses SSRC 0 and
   sample-clock timestamps. Bench verifies payload/sequence/timestamp and AAC
   decode on synthetic receiver. Add encrypted-path vector/nonce and receiver
   timing tests; no arbitrary key/cipher changes. UDP local success is not
   receiver ACK.
10. LogBundle currently filters only lines containing passphrase= or
    connect-network and can include all system log lines and preference values.
    Do not enable wholesale RTSP/plist dumps. Use typed allowlisted diagnostics,
    redacted identifiers and explicit opt-in for broader system logs; test
    known secret patterns including multiline blobs. No raw session keys,
    nonce secrets, credentials or private keys in exported reports.
11. CI mutates the locked Cargo checkout with anchored Python scripts.
    Preserve locked dependency and verify patch applicability, hashes, test/APK
    parity; consider a separately reviewed, licensed reproducible dependency
    patch mechanism. Do not silently update the upstream fork.

## 5. Target state machine and invariants

DISCONNECTED -> CONNECTED -> CAPABILITIES_READY -> VIDEO_READY ->
AUDIO_REQUESTED -> RESOURCE_PENDING -> RESOURCE_GRANTED -> AUDIO_PREPARED ->
AUDIO_SETUP_OK -> TRANSPORT_READY -> AUDIO_ACTIVE (local first RTP submission) ->
RECEIVER_PROGRESS (when measurable).
Encoder/PCM preparation may be precomputed without granting resource or
sending data; it is an independent readiness flag. AUDIO_ACTIVE is not an
audible-playback assertion. Any stale grant, invalid response, EOF, user stop,
timeout or unavailable data source -> RECOVERY/ERROR. Only confirmed readiness
and current generation can progress. Media transport starts only on valid
SETUP, valid ownership and profile-specific activation gate. Keep one-shot
manual permission for BMW experiments. No automatic fallback or repeated
attempt on the failing receiver. Recovery prioritizes normal car controls
and phone routing; no assertion that repeated head-unit reboots are harmless.

Use a pure plan selector and a transition reducer, separate from async I/O,
with evidence per rule (receiver-declared, bench-observed, hardware-verified,
unknown). Keep exact firmware/profile version, no brand-wide extrapolation.
Prefer a minimal explicit strategy set: ActivationPolicy::ExistingRecord,
ActivationPolicy::AdditionalRecord, Unsupported/Unverified. Tests exercise both;
no automatic cycling on a live car.

## 6. Source audit

- Apple WWDC16 722, 723:
  https://developer.apple.com/videos/play/wwdc2016/722/
  https://developer.apple.com/videos/play/wwdc2016/723/
  Official architecture: compressed wireless media AAC-LC, AAC-ELD/Opus for
  other audio, mainAudio/mainScreen managed, alternateAudio available for
  prompts, controller modesChanged and accessory changeModes. Public talks
  do not specify an NBT Evo SETUP/RECORD wire sequence.
- CarDeck docs/knowledge/audio-channel.md, blob d492aec4edadfe0b3ee106adebfd829f4bd54fe1:
  https://github.com/shaonialife/cardeck/blob/main/docs/knowledge/audio-channel.md
  Reports Audi real-car success 2026-10-17 with screen SETUP, data connection,
  first RECORD, video, audio SETUP and second RECORD. Type 100 media PCM
  48/44.1k, not our legacy 102 AAC case. Also describes role-specific selection
  and source routing cleanup. Evidence of another implementation, not a BMW spec.
- DroidCar docs/PROTOCOL-NOTES.md, blob 00ee50c6ff9c2f8c7eb5bf97d358418b215dd76d:
  https://github.com/ezn24/DroidCar/blob/main/docs/PROTOCOL-NOTES.md
  Notes independent UDP/RTSP/screen heartbeats and multiple resource/session
  cases; document also reports later correction that heartbeat fixes alone
  did not solve a particular Audi failure. Some evidence references CarDeck;
  do not count it as wholly independent hardware validation.
- OCBM docs/carplay/06_AV_PIPELINE.md, blob ea29abb5f1e04a4d961e3a04028287e26eb2c28a:
  https://github.com/lvalen91/ocbm/blob/main/docs/carplay/06_AV_PIPELINE.md
  Reports iPhone type 102 AAC-LC stereo 48k, spf 1024, latency 1000 ms;
  100/101 80 ms. Receiver advertised catch-all zero latencies and authors
  explicitly qualify applicability to stock receivers. High-latency legacy
  102 UDP is distinct from newer buffered TCP path. Resource commands do not
  themselves identify the stream. Proxy AU-forwarding timestamps are not
  direct first-RTP measurements.
- CPC200-CCPA resources:
  https://github.com/lvalen91/CPC200-CCPA_resources
  audio_protocol.md (c8b1d81289d8a8c7f31d482c322cb5cf26d275d6) is chiefly
  adapter-to-host USB PCM framing, not BMW AirPlay. inbound_session_sequence.md
  (b236e08945d099fac171532daf8d264b48de1391) is adapter host control.
  MFi_research/capture/carplay-20260521-101016/ANALYSIS.md
  (d308890b7e0e914fa517b762a830a602972b1249) describes an actual adapter
  capture, AirPlay 320.17; raw pcap files were not present in the inspected
  public tree. Do not claim inspection of those raw captures or BMW equivalence.
- CatPlay: https://github.com/catplay-labs/catplay and pinned cfraz89 fork.
  Sender SETUP, guard lifecycle, CSeq map, cipher selection and RTP are relevant;
  wired proxy and receiver fixes do not prove direct wireless BMW behavior.
- scrcpy doc/audio.md, blob c712b4c96cec4aa06111526e6bd67e17070d1a4f:
  https://github.com/Genymobile/scrcpy/blob/master/doc/audio.md
  Describes REMOTE_SUBMIX output routing and playback capture that apps can
  opt out of. Relevant to generic Android audio capture/recovery, not the
  present 102 RTSP failure.

License gate (repository metadata, not legal clearance): CarDeck MIT,
DroidCar GPL-3.0, OCBM Unlicense, CPC200-CCPA_resources MIT, scrcpy Apache-2.0;
CatPlay upstream and current fork report no license metadata. Check actual
license files, individual file provenance and third-party material before
reuse; publicly accessible code is not automatic permission. Existing
AaSession.kt identifies AGPL-3.0-derived sources, so audit distribution
obligations in addition to the native dependency. No third-party code copied
by this audit. Official Apple public architecture is not a complete MFi
specification or distribution authorization.

## 7. TEST21 already built, then next gates

TEST21 281b606ea20d4d0de844343bd983674c23e097c5 was built before this audit.
Run 47549718771: 65 passed, 0 failed, four new single-RECORD cases; local
FFmpeg decode 440/880 Hz, stereo separation 63.5 dB; signed APK artifact
15944953345. Existing tests preserve two-RECORD cases. This demonstrates
sender behavior against a localhost fixture, not xcertplay or NBT Evo.
No new build is requested here. Treat TEST21 as a controlled diagnostic,
not a universal release. Do not repeat previous rebooting versions.

Ordered next work:
A. Review TEST21 on actual compatible external receiver if available; acquire
   genuine iPhone/NBT Evo control trace or read-only HU diagnostics if possible.
   For a stationary vehicle trial stop on unexpected session loss/reboot,
   preserve evidence, never keep automatically reconnecting.
B. Establish exact stage at which TEST21 differs: SETUP, first UDP submitted,
   observed feedback 102 sampleTime, audio, TCP EOF, delayed reset. If EOF
   persists even without RECORD2, discard RECORD2-only hypothesis.
C. Build pure capability/profile and lifecycle modules on bench only, with
   mocked + actual decoded capability fixtures, missing field tests, response
   mismatch, event during pending SETUP, cancellation, no early RTP, privacy
   tests. Verify actual external receiver before making a compatibility claim.
D. Separate experiment for requested audio latency if evidence supports it;
   separately investigate control/sync and stream IDs in the negotiated
   cipher mode. One behavioral variable per hardware experiment.
E. Before next APK, compare source diff and protocol trace, reproduce all
   existing regression tests, independently decode output, verify signed
   package; no claim of hardware success from CI alone.

This is a documentation-only audit branch. It does not merge or modify
TEST20B/TEST21, does not initiate a new test build, and does not resolve the
unknown internal BMW reboot reason.
