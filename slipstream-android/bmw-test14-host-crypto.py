#!/usr/bin/env python3
"""Offline TEST14: select CatPlay's existing Android-compatible AES backend in CI.
Keep Docker's default security policy. No changes to wire encryption or APK code.
"""
import os
from pathlib import Path
root = Path(os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")))
matches = [
    p for p in (root / "git/checkouts").glob("catplay-*/*/core/catplay_hap/src/aes/mod.rs")
    if p.parents[4].name.startswith("0f3262c")
]
if len(matches) != 1:
    raise SystemExit(f"Expected one locked CatPlay checkout, got {matches!r}")
path = matches[0]
src = path.read_text()
old = '''#[cfg(all(feature = "mips_prefers_af_alg", not(target_os = "android")))]
pub(crate) use ctr_kernel::AfAlgCtrAes128 as Aes128CtrBackend;
#[cfg(all(any(not(feature = "mips_prefers_af_alg"), target_os = "android"), feature = "openssl"))]
pub(crate) use ctr_openssl::Aes128CtrOpenSsl as Aes128CtrBackend;
#[cfg(all(any(not(feature = "mips_prefers_af_alg"), target_os = "android"), not(feature = "openssl")))]
pub(crate) use ctr_soft::Aes128CtrSoft as Aes128CtrBackend;'''
new = '''// TEST14 host CI: use the same userspace backend selection as Android.
#[cfg(feature = "openssl")]
pub(crate) use ctr_openssl::Aes128CtrOpenSsl as Aes128CtrBackend;
#[cfg(not(feature = "openssl"))]
pub(crate) use ctr_soft::Aes128CtrSoft as Aes128CtrBackend;'''
if src.count(old) != 1:
    raise SystemExit("AES backend selection anchor absent or already patched")
path.write_text(src.replace(old, new))
print("TEST14: existing userspace AES backend selected for both scheduler variants")
