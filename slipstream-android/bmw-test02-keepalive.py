#!/usr/bin/env python3
"""Experimental BMW keep-alive patch for the exact locked CatPlay revision."""
import os
import subprocess
from pathlib import Path

REV = "0f3262c2d17c9581ed2bea422d30e938ee25deab"
REL = "carplay/catplay_carplay/src/keep_alive/keep_alive_client.rs"
root = Path(os.environ["CARGO_HOME"]) / "git" / "checkouts"
matches = []
for path in root.glob("catplay-*/*/" + REL):
    checkout = path.parents[4]
    rev = subprocess.check_output(
        ["git", "-C", str(checkout), "rev-parse", "HEAD"], text=True
    ).strip()
    if rev == REV:
        matches.append(path)
if len(matches) != 1:
    raise SystemExit(f"Expected exactly one CatPlay checkout at {REV}; got {matches!r}")
path = matches[0]
source = path.read_text()
old = "const PING_INTERVAL: Duration = Duration::from_millis(10000);"
new = "const PING_INTERVAL: Duration = Duration::from_millis(3000);"
old_log = "Ok(_) => {\n            }"
new_log = 'Ok(_) => {\n                debug!("BMW TEST 02: UDP keepalive sent (3s interval)");\n            }'
if source.count(old) != 1 or source.count(old_log) != 1:
    raise SystemExit("Unexpected CatPlay keepalive implementation; refusing to patch")
path.write_text(source.replace(old, new).replace(old_log, new_log))
print(f"Patched CatPlay {REV}: UDP keepalive 10000 -> 3000 ms")
