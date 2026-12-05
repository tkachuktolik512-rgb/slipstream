# TEST24 — independent CarPlay resources
Baseline TEST23 448129e6442b42e0586d44c34a9e45fbb0845587, CI run 47564007067 succeeded.
User reports TLS BAD_DECRYPT absent; steering voice at 21:37:13 triggered
RecognizingSpeech then tunnel/session ended; native MainScreen Take at
21:40:10 similarly ended session. Raw TEST23 logs not available in this chat.
Source audit: bmw17b_modes_valid couples screen, audio, speech, call, nav;
both tick and ChangeModes cancel output.stop; both video selects interpret
that cancellation as session failure. AltAudio guard was owned by worker.
Apple WWDC16 723 https://developer.apple.com/videos/play/wwdc2016/723/
describes independent screen/audio resources and native speech ownership,
Borrow/Unborrow and Take/Untake; not a BMW-specific wire trace.
Changes:
- Preserve existing initial modes/SETUP order and automatic readiness checks.
- ChangeModes transactional resource arbitration retained; native Speech
  accepted as accessory state, not phone assistant. Explicit Untake of
  unclaimed resource aligns local state with CatPlay wire ControllerHas
  default. Never take from an accessory-owned or borrowed screen by force.
- Screen ownership loss stops new video enqueue, retains guard and keepalive;
  return to controller requests IDR, never forwards touch while hidden.
  Steering key mapping unchanged. A no-URL receiver RequestUI may explicitly
  request foreground (OCBM docs/carplay/06_AV_PIPELINE.md); a permitted
  user-priority screen claim sends modesChanged and waits for ACK before
  video. Borrowed screen/Never/native speech/call constraints block it;
  URLs are not supported. New ChangeModes supersedes a pending UI ACK.
  No timer-based reclaim or speculative request. If BMW closes screen TCP, CatPlay
  still treats the transport failure as fatal; no unverified second SETUP.
- Audio worker cancellation no longer cancels video or iAP2; AltAudio guard
  lives with session. Native speech/call or accessory mainAudio gates actual
  PCM, flushes stale audio and keeps established RTP clock with silence.
  This is a candidate for legacy BMW, not a proven native-audio protocol.
  Resume only on current ownership and actual arriving PCM, no PLAY injection.
  If ownership changes during initial grant/setup, abort one media attempt;
  no automatic retry after uncertain negotiation.
- RequestSiri on legacy BMW returns RTSP 501 (generic unsupported status,
  not confirmed BMW-specific); does not forward voice key or pretend Siri.
  Other legacy HID mapping unchanged. No assistant, mic or telephony added.
- Actual control/stream EOF and video source end still terminate session
  with diagnostics; no automatic reconnect on real failure. Existing TEST23
  AA TLS recovery preserved without modifications.
- Add PCM depth in ms, mute discarded frames and nonzero PCM resume interval;
  add first accepted PCM after flush to nonzero encoder output interval;
  add per-stream last submitted RTP sequence/timestamp from clear header.
  No buffer sizes, resampling, gain, latency, cipher, stream IDs, RECORD or
  wire descriptors changed. 40ms prebuffer/200ms cap remain in TEST24.
- Separate proposed buffer experiment: 200ms prefill/300ms hard cap, compare
  same gap pattern (75ms max reported), bounded drop-oldest, 10ms tick.
  Not active in this APK. Three underruns suggest starvation but do not
  prove all audible interruptions; 38ms RTP gap vs nominal 23.22ms.
  12.6s camera pause user-confirmed system focus, not a bug.
- Tests: actual CatPlay resource manager transactions, PCM gate and existing
  extended sender trial including mute/resume; no new RECORD or SETUP.
  Host TLS and full regression, AAC decode, APK markers/signature required.
  Actual BMW command/recovery behavior needs stationary vehicle test.
