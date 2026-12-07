#!/usr/bin/env python3
"""Independent decode of actual local RTSP peer payload, not a constructed dict."""
import plistlib
import sys

with open(sys.argv[1], "rb") as f:
    data = f.read()
assert data.startswith(b"bplist00"), "expected binary plist"
streams = plistlib.loads(data)["streams"]
assert len(streams) == 1
s = streams[0]
for k, expected in {
    "type": 102, "audioType": "media", "audioFormat": 1 << 22,
    "audioLatencyMs": int(sys.argv[2]) if len(sys.argv)>2 else 100, "spf": 1024, "input": False,
}.items():
    assert s.get(k) == expected, (k, s.get(k), expected)
assert type(s.get("spf")) is int
assert type(s.get("audioFormat")) is int
assert type(s.get("controlPort")) is int and 0 < s["controlPort"] <= 65535
print("TEST20B decoded actual outgoing bplist:", s)
