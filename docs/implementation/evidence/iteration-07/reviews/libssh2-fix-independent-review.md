# Independent review: libssh2 publickey patchset

Reviewed 2026-10-28, read-only, against `/Users/ngominhtrung/orca/workspaces/mac-remote-workspace/mrw-libssh2-fix` and the follow-up report at `/Users/ngominhtrung/orca/workspaces/mac-remote-workspace/mrw-libssh2-review-final/reports/libssh2-fix-review-final-followup.md`. The target worktree was not changed.

## What this change does:

The vendor tree patches `libssh2-sys 0.3.3` and adds a loopback regression that invokes the C publickey subsystem after host-key comparison and public-key authentication. The source now fixes the four findings listed as outstanding in the follow-up report, but additional publickey fixes already present in upstream `master` are still absent.

## Findings

### Must fix before exposing the publickey subsystem

1. **Remote publickey responses can still trigger out-of-bounds reads** (`vendor/libssh2-sys-0.3.3/libssh2/src/publickey.c:469-478, 533-535, 256-275`)
   - **What this is:** `publickey_init()` parses the server's version or status response, and `publickey_response_success()` parses add/remove responses.
   - **Problem:** The version case reads four bytes from `s` after checking only the total packet length; a valid `string("version")` with no version integer passes the earlier total-length check and reads past the packet. The init status and add/remove status paths similarly compare total length to 8 instead of checking the bytes remaining after the response name. `publickey_response_success()` also returns on short responses without freeing `data`. Upstream fixes these paths in [`edec1cce`](https://github.com/libssh2/libssh2/commit/edec1cce27a309399a9d174b73fef9b997148fbb), [`e3fba528`](https://github.com/libssh2/libssh2/commit/e3fba528d4aacbcafe12701b93943c543309d6d1), [`ceaa7e13`](https://github.com/libssh2/libssh2/commit/ceaa7e139f400e737ad83c2d9a29d29c7f96690c), and [`1b3af90c`](https://github.com/libssh2/libssh2/commit/1b3af90c8e9073aa8f66e4721661333e91ece9f2).
   - **Fix:** Port the remaining-length checks, free received buffers on all short-response exits, and add malformed init/version, init/status, and add/remove status cases to the runtime fixture.
   - **If we skip it:** A server that the client explicitly asks for the publickey subsystem can make libssh2 read beyond a heap packet. The MRW app currently has no `libssh2_publickey_*` caller, so this does not block its current SSH/SFTP call paths.

2. **Nonblocking list fetch loses accumulated keys on `EAGAIN`** (`vendor/libssh2-sys-0.3.3/libssh2/src/publickey.c:895-903, 1306-1311`)
   - **What this is:** `list`, `keys`, and `max_keys` are local to one `libssh2_publickey_list_fetch()` call.
   - **Problem:** If the client parses a key and the next response is not ready, line 899 returns `EAGAIN` without saving the accumulated list. Retrying can omit the already parsed key and leak its allocations; the added test sets the session to blocking mode and does not cover this sequence.
   - **Fix:** Port upstream [`b4e6761d`](https://github.com/libssh2/libssh2/commit/b4e6761de0e6ea8a6592ea5407d721282292432c) and test a nonblocking server that pauses after a key response.
   - **If we skip it:** Publickey list results can be incomplete and memory can be leaked for nonblocking callers. This API is not used by the current app.

3. **The server can grow the publickey list without a key-count limit** (`vendor/libssh2-sys-0.3.3/libssh2/src/publickey.c:993-1011`)
   - **What this is:** Each `PUBLICKEY` response grows a list in batches of eight until the server sends a terminal status.
   - **Problem:** There is no count ceiling, so a malicious server can stream keys indefinitely and force increasing allocations. Current upstream caps the list at 32,768 entries in [`14b9d877`](https://github.com/libssh2/libssh2/commit/14b9d8771c16f54c9e56d343e8b7d32c285b10c9).
   - **Fix:** Port the upstream cap and add a boundary test for the rejected next entry.
   - **If we skip it:** A publickey-subsystem caller can exhaust client memory by fetching a very large list. The current app does not call this API.

4. **Publickey add/remove still trusts caller-provided pointers and lengths** (`vendor/libssh2-sys-0.3.3/libssh2/src/publickey.c:609-658, 757-779`)
   - **What this is:** The public C API builds packets from caller-provided key names, blobs, and attributes.
   - **Problem:** It checks `pkey` but does not validate the other pointers, attribute count, or packet lengths before traversing, allocating, and copying. Invalid or oversized inputs can crash or overflow the packet-size arithmetic.
   - **Fix:** Port upstream [`d47298d5`](https://github.com/libssh2/libssh2/commit/d47298d5f96e2d9ad43f0a2c08ac84d57eb6e0ac).
   - **If we skip it:** A caller using add/remove with invalid input can crash or corrupt memory. The Rust `ssh2 0.9.6` wrapper and current MRW call graph do not expose these operations.

### Should fix

5. **The follow-up report no longer describes the target tree** (`reports/libssh2-fix-review-final-followup.md`; target source references below)
   - **What this is:** The report says findings 1–4 remain, says the allocator uses Rust `std::alloc`, and says the fixture only exercises v1 comments.
   - **Problem:** The current target has a 1024-attribute cap at `publickey.c:1207`, a frame cap before allocation at `:156`, partial-row cleanup at `:1350`, offset-based bounds checks, a libc allocator at `ssh_sftp.rs:1346-1403`, and v2 count/truncated-attribute/frame cases at `ssh_sftp.rs:1587-1617`.
   - **Fix:** Replace or amend the follow-up report to mark those five items resolved and include the remaining upstream gaps above.
   - **If we skip it:** Reviewers may reject fixes already present and may miss the outstanding publickey issues listed here.

6. **The patch inventory omits the provenance for the terminator-slot fix** (`vendor/libssh2-sys-0.3.3/PATCHES.md:38-50`)
   - **What this is:** The source clears the reserved terminator entry with `(max_keys + 1 - keys)` at `publickey.c:1010-1011`, matching upstream [`ad16eb11`](https://github.com/libssh2/libssh2/commit/ad16eb11), but the commit is not listed in the patch table.
   - **Problem:** The narrative describes the behavior but does not provide its upstream commit provenance; the table also does not record the later publickey fixes that remain unported.
   - **Fix:** Record `ad16eb11` and clearly scope the table as the selected backports rather than a complete current-upstream publickey hardening set.
   - **If we skip it:** The vendor patch history is harder to reproduce and audit.

## Findings from the named follow-up report that are resolved in the target

- Attribute-count overflow: `num_attrs > 1024` rejects before allocation at `publickey.c:1207-1211`; the fixture sends 1,025 attributes.
- Unbounded outer frame allocation: `receive_packet_len` is compared to `LIBSSH2_PACKET_MAXPAYLOAD` before `LIBSSH2_ALLOC` at `publickey.c:155-162`; the fixture sends a 40,001-byte frame length.
- Partial v2 attribute cleanup: `libssh2_publickey_list_free()` continues while either `attrs` or `packet` is non-null at `publickey.c:1350`; the fixture truncates an attribute value after allocating the array and later checks publickey-stage allocations.
- Bounds checks: the list-fetch variable-field checks use packet length, parsed offset, and required bytes; no `pkey->listFetch_s + ...` check remains. The included source-presence test checks this shape, while the runtime test covers several malformed cases. The init version/status exceptions above still need their own remaining-length checks.
- Allocator pairing: the current callbacks use `libc::malloc`, `realloc`, and `free`, so the raw OpenSSL frees use the same allocator family. The tracker filters pre-publickey authentication allocations using an allocation-ID floor.

The follow-up report's test description is stale: the current fixture covers v1 oversized/truncated comments, v2 excessive attributes, a truncated v2 attribute value, and an oversized outer frame. The test does not cover the remaining upstream malformed-init/add-remove cases, nonblocking `EAGAIN`, or a public-key count boundary.

## Provenance and integration readiness

- The local cached `libssh2-sys-0.3.3.crate` archive SHA-256 is `0f5eb74291e8691cab524a01274a1b1e7742b1a94f29d8b101d8aadc8372c1cd`, matching `PATCHES.md`. Comparing the extracted crate source with `vendor/libssh2-sys-0.3.3` shows only the four intended C files (`sftp.c`, `openssl.c`, `publickey.c`, `transport.c`) plus `PATCHES.md` differ (ignoring Cargo's `.cargo-ok` marker).
- Both Cargo roots (`apps/desktop/src-tauri` and `tests/feasibility`) patch crates.io `libssh2-sys` to the same vendor path; both lockfiles resolve version 0.3.3 as a path package.
- Current product code uses SSH public-key authentication and SFTP, but `rg` found no `libssh2_publickey_*` calls under `apps/`; calls are in the new feasibility test only. The app can therefore use this vendor tree for its present SSH/SFTP scope, provided nobody describes the optional publickey subsystem as generally safe or adds a caller before the remaining fixes are ported.
- Upstream [`RELEASE-NOTES`](https://github.com/libssh2/libssh2/blob/master/RELEASE-NOTES) identify the additional publickey changes above; the checked upstream patch files date the `edec1cce`, `e3fba528`, `ceaa7e13`, and `1b3af90c` fixes to June/July 2026 and the `b4e6761d` / `14b9d877` fixes to September 2026. The selected fixes in `PATCHES.md` are genuine upstream changes adapted to this crate's macro names, but they are not the complete current-master publickey hardening set.

## Verdict

Ship for the current MRW app call graph only. Do not expose or describe the publickey subsystem as safe until findings 1-4 are addressed; update the stale follow-up report and record `ad16eb11` in `PATCHES.md`.

Not checked: I did not rerun the local integration runner or execute a 32-bit build/runtime. The follow-up report records a passing local runner, but this review established the present behavior by source inspection and patch comparison only.
