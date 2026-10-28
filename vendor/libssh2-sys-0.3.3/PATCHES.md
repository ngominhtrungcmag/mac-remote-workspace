# libssh2-sys 0.3.3 security patches

This is the exact published `libssh2-sys 0.3.3` crate source, patched locally.
As of 2026-10-28, `libssh2-sys 0.3.3` and its compatible `ssh2 0.9.6` wrapper
were the latest crates.io releases, and libssh2 1.11.1 was the latest official
release ([crates.io](https://crates.io/crates/libssh2-sys),
[libssh2 releases](https://github.com/libssh2/libssh2/releases)). Neither
published source included these fixes. The base crates.io archive SHA-256 is
`0f5eb74291e8691cab524a01274a1b1e7742b1a94f29d8b101d8aadc8372c1cd`; the
upstream Rust wrapper source commit is recorded in `.cargo_vcs_info.json`.

The original vendoring change contains only these four security patches:

| CVE | Upstream libssh2 commit | File |
|---|---|---|
| CVE-2026-66032 | [`5e4776146552d898b9c0e1b313cd093fa8dc92d0`](https://github.com/libssh2/libssh2/commit/5e4776146552d898b9c0e1b313cd093fa8dc92d0) | `libssh2/src/sftp.c` |
| CVE-2026-66033 | [`a2ed82d40964bbc0d64cd717aa0a5a892117d2e6`](https://github.com/libssh2/libssh2/commit/a2ed82d40964bbc0d64cd717aa0a5a892117d2e6) | `libssh2/src/openssl.c` |
| CVE-2026-66034 | [`a13bb6c773f0d55ad1628cede57e99803cd898d9`](https://github.com/libssh2/libssh2/commit/a13bb6c773f0d55ad1628cede57e99803cd898d9) | `libssh2/src/publickey.c` |
| CVE-2026-66035 | [`42e33d81577ed4b95d4b4f6f845e5ee8efe5eeb4`](https://github.com/libssh2/libssh2/commit/42e33d81577ed4b95d4b4f6f845e5ee8efe5eeb4) | `libssh2/src/transport.c` |

The published crate renames upstream allocator/debug macros, so the SFTP and
EtM hunks use this source tree's `LIBSSH2_FREE` and `_libssh2` names. The EtM
length guard remains before the first block decrypt, and its failed-packet path
frees and clears `p->payload`, matching upstream `SSH2_SAFEFREE` behavior.

## Publickey review follow-ups

After an independent review on 2026-10-28, three additional upstream publickey
fixes were applied to the same `publickey.c` file. They do not replace or alter
the four original patches above:

| Issue | Upstream libssh2 commit | Change |
|---|---|---|
| CVE-2026-58051 uninitialized cleanup entry | [`a9758da45a52bc8c630ec9493804d0c6ea30b24a`](https://github.com/libssh2/libssh2/commit/a9758da45a52bc8c630ec9493804d0c6ea30b24a) | Zero the newly allocated current publickey list entry before parsing it. |
| 32-bit length wrap in variable-length fields | [`7c8a170c6dca3cd4cf24de836f43ba1a20e662d5`](https://github.com/libssh2/libssh2/commit/7c8a170c6dca3cd4cf24de836f43ba1a20e662d5) | Reject publickey element lengths above `LIBSSH2_PACKET_MAXPAYLOAD` before pointer arithmetic. |
| Receive-packet double free during cleanup | [`86301ab514a572e42c36d50a7ae4999f7f3e1702`](https://github.com/libssh2/libssh2/commit/86301ab514a572e42c36d50a7ae4999f7f3e1702) | Transfer ownership to the caller and clear the receive buffer pointer and length. |

The 2026-10-28 follow-up review identified four more upstream publickey fixes;
they are ported in the same file:

| Issue | Upstream libssh2 commit | Change |
|---|---|---|
| Attribute-count multiplication overflow on 32-bit | [`34497525929b9a47f03dfb81887ac896202b7e12`](https://github.com/libssh2/libssh2/commit/34497525929b9a47f03dfb81887ac896202b7e12) | Reject more than 1024 attributes before allocating the array. |
| Unbounded peer-controlled publickey frame allocation | [`c0e20202ffb3dea8ee022c59151a7f0339b1eb71`](https://github.com/libssh2/libssh2/commit/c0e20202ffb3dea8ee022c59151a7f0339b1eb71) | Reject packet lengths above `LIBSSH2_PACKET_MAXPAYLOAD` before allocation. |
| Attribute array leak on malformed v2 response | [`c2f1a3a21b4c922cbcf50bf7c009b740141a1e7a`](https://github.com/libssh2/libssh2/commit/c2f1a3a21b4c922cbcf50bf7c009b740141a1e7a) | Include the current partially parsed row in cleanup and free only non-null members. |
| Pointer-addition bounds checks | [`a0334dbe952950da6489876c6592b478938384fb`](https://github.com/libssh2/libssh2/commit/a0334dbe952950da6489876c6592b478938384fb) | Compare buffer lengths against parsed offsets and required bytes throughout publickey parsing. |

The crate uses `_libssh2_error` and `LIBSSH2_*` macro names in place of the
upstream CMake source names. List growth clears the reserved terminator slot as
well as the key rows because this crate allocates `max_keys + 1` entries.
List-fetch also preserves receive errors set by the packet reader; this keeps an
oversized-frame boundary error distinct from a socket timeout.
