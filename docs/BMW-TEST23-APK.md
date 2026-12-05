# TEST23 — inner Android Auto bridge stabilization
Baseline TEST22 d4a8da71c6231f8211f8c6846e95e308d927ea97 unchanged.
User reports >6 minutes of CarPlay, auto media, steering keys, metadata;
TLS BAD_DECRYPT/BAD_RECORD_MAC at 20:38:43.941, then focus loss, AA media end,
and next AA TCP connection quiet for ~15s; CarPlay feedback continued.
The full TEST22 ZIP is not available in this chat; timeline is user-reported.
Audit: AapLink encrypted under engine lock, then released it before independently
synchronized write. Concurrent ACK/HID/refocus can reverse TLS record order.
Oracle SSLEngine docs require wrap output delivered in generation order:
https://docs.oracle.com/en/java/javase/26/docs/api/java.base/javax/net/ssl/SSLEngine.html
Old read discarded remaining TLS bytes and did not check unwrap status; old
send did not check wrap status/consumption. Handshake exceptions bypassed end().
Old dial reused decoder surface and did not await cleanup; callbacks lacked
generation protection. These are concrete defects, not proof of the observed cause.

Changes:
- AaTlsRecords shared by production AapLink and host Java test; serialize wrap
  through TCP frame submission; engine access synchronized separately, read
  outside lock; consume every record in a frame; fail closed on partial record
  at AAP boundary, post-auth renegotiation, invalid lengths/status/no progress.
  This assumes complete TLS records inside AAP frame; cross-frame TLS record
  splits and post-auth renegotiation are not implemented or assumed supported.
  No certificate, cipher, TLS version or CarPlay crypto policy changes.
- AapLink checks handshake writes and payload types, rejects pre-auth send,
  invalidates failed transport and closes socket. Log protocol phases only.
- AaSession finally cleanup, clears fragment/channel/pointer/PCM state and
  decoder, signals completion; every reconnection uses new link/engine/session.
- AndroidAuto recovery replaces only AA producer surface, waits for cleanup,
  identity/generation guards and bounded consecutive failures; no CarPlay
  renegotiation. After exhaustion user may reopen AA/restart HUS; cannot force
  external Android Auto server to reset via supported API. Initial missing
  server still polled. Playback remains subject to Android Auto/player focus
  requests; no blind PLAY key, no forced playback. Focus response and permitted
  local player state (only playing/paused/stopped/unknown) are logged.
  Manual exit attempts a bounded goodbye; failed TLS closes directly. A new
  generation waits for any old cleanup even if manual stop's join timed out.
  Actual external server recovery remains unverified.
- Stale key callbacks bound to old session, existing key mapping unchanged.
- PCM counters report overflow/underrun, queue/peak depth, discarded and
  injected silence frames, max accepted PCM interval. Existing queue sizes,
  resampling, gain and underflow behavior unchanged.
- RTP counters separate 101/102: prepared/submitted/not submitted/bytes and
  max submission gap. These are local UDP counters, not receiver ACK.
- Real JSSE host regression: concurrent writers, multi-record input, truncated
  record invalidation, deliberately reversed-record rejection, write-failure
  invalidation and fresh session; Rust regression includes existing
  68 cases and new PCM counter test. Android AA server not available in CI.
- Preserve SETUP, initial RECORD, absent RECORD2, 44.1k stereo AAC-LC,
  latency=100, stream IDs, cipher, metadata, steering mapping, CarPlay video
  and resource policy. No changes to airplay.rs or descriptor/codec.
