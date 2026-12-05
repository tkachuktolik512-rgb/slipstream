# TEST19B control-plane bench

Uses the actual pinned CatPlay transmitter and existing Slipstream media output
worker with a local RTSP peer, extending the TEST17B regression. The peer now
counts AltAudio teardown by decoded TEARDOWN stream type, rather than inferring
it from position in the sequence. Three extra cases retain the AltAudio guard:
successful 102 SETUP + second RECORD + RTP capture; explicit 500 rejection;
no SETUP response. Failure cases require exactly one media SETUP, no second
RECORD, no media RTP, stopped worker and disabled PCM bridge, and no explicit
AltAudio teardown before the observation ends. This does not claim that AltAudio
or video stays alive after the remote connection is lost.

This fixture intentionally permits simultaneous streams for the success case.
It establishes behavior of our sender only, not whether BMW permits this
sequence or a second RECORD. It does not imitate BMW firmware or use a real
iPhone capture. No change to production control flow or dependency and no
APK assembly; the existing TEST19 bench workflow runs again on this commit.
The original TEST17B delayed/rejected cases remain. Review actual CI logs
before judging results. A separate vehicle compatibility decision is still
needed; no automatic enablement of 102.
