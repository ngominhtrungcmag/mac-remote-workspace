# Independent follow-up review: libssh2 fix

Reviewed 2026-10-28 against `/Users/ngominhtrung/orca/workspaces/mac-remote-workspace/mrw-libssh2-fix`, following the earlier report at `/Users/ngominhtrung/orca/workspaces/mac-remote-workspace/mrw-libssh2-review/reports/libssh2-fix-review.md`. This was review-only; the target worktree was not modified.

## What this change does

The follow-up applies upstream publickey fixes for initialized list rows, capped variable fields, and receive-buffer ownership, then adds a loopback SSH regression for malformed v1 comments. The regression reaches the real C publickey subsystem after host-key verification and authentication; it is not just a source-text check.

## Findings

### Must fix before enabling the publickey subsystem for untrusted peers

1. **High, 32-bit: untrusted v2 attribute count can overflow the allocation size.** `publickey.c:1162` reads `num_attrs` from the server, and lines 1173–1182 multiply it by `sizeof(libssh2_publickey_attribute)` and then iterate that count. The new per-field caps do not cap `num_attrs`; on 32-bit, the multiplication can wrap to an undersized allocation followed by out-of-bounds writes. Upstream separately caps the count at 1024 in [commit 34497525](https://github.com/libssh2/libssh2/commit/34497525929b9a47f03dfb81887ac896202b7e12).

   **Fix:** port the upstream count cap and reject the packet before allocation. **If skipped:** a malformed publickey v2 response can corrupt heap memory on 32-bit builds.

2. **High: the publickey framing length is allocated before it is bounded.** `publickey.c:155–157` converts the peer-provided 32-bit length and immediately passes it to `LIBSSH2_ALLOC`. A malicious subsystem can request a very large allocation before supplying the payload. Upstream added a packet-size guard in [commit c0e20202](https://github.com/libssh2/libssh2/commit/c0e20202), listed in the [upstream release notes](https://github.com/libssh2/libssh2/blob/master/RELEASE-NOTES).

   **Fix:** port the upstream maximum-payload check before allocation. **If skipped:** enabling this subsystem leaves a remote memory-exhaustion path.

3. **Moderate: malformed v2 attributes leak the current entry's `attrs`.** The parser allocates `list[keys].attrs` at lines 1171–1180, then later malformed/truncated fields jump to `err_exit` (for example lines 1189–1193). `libssh2_publickey_list_free` stops when `p->packet` is null at line 1302, but the current row's packet is not assigned until line 1259, after all attributes parse. The row is zeroed at 997, so cleanup safely skips it but leaks its allocated `attrs`. Upstream fixes this error path in [commit c2f1a3a2](https://github.com/libssh2/libssh2/commit/c2f1a3a2).

   **Fix:** port the upstream error cleanup and add a malformed-v2 runtime case that fails after attribute allocation. **If skipped:** repeated malformed list responses can leak memory.

4. **Moderate, parser hardening: capped lengths still use pointer-addition bounds checks.** The new `LIBSSH2_PACKET_MAXPAYLOAD` guards at lines 1014 and 1196–1201/1229–1234 address the earlier unbounded-length issue, but parser checks still form expressions such as `listFetch_s + name_len` (lines 1203–1204). Upstream later rewrote these checks to compare remaining lengths in [commit a0334dbe](https://github.com/libssh2/libssh2/commit/a0334dbe). Porting that change would make the bounds proof independent of pointer-overflow rules.

   **Fix:** use upstream's remaining-length checks. **If skipped:** the main oversized-field wrap is addressed, but the parser retains less robust pointer arithmetic than current upstream.

### Test-harness correctness

5. **The custom allocator is incompatible with raw frees in the exercised authentication path, and the reported 72-byte remainder is stale bookkeeping.** The test's callbacks allocate with Rust `std::alloc::{alloc,realloc,dealloc}` (`ssh_sftp.rs:1349–1408`). In the OpenSSL 3 path, `openssl.c:2965` allocates a 72-byte ECDSA signing buffer with `LIBSSH2_ALLOC`, then line 2986 releases it via `OPENSSL_clear_free`; similarly, line 3494 allocates the 133-byte EC public-key buffer with `LIBSSH2_ALLOC`, then line 3568 releases it with raw `free`. These releases bypass the callback and violate the allocator-family contract for Rust allocations.

   A temporary instrumented copy in `/tmp` showed the 72- and 133-byte records already present immediately after `libssh2_userauth_publickey_fromfile_ex`, before `libssh2_publickey_init`; the records remained after publickey shutdown and session free. Backtraces point to the two OpenSSL call sites above. The publickey handle and list allocation were released through the callbacks. Thus the 72-byte record is not an allocation retained by the malformed-packet path; it is a stale tracker entry for memory released outside the callbacks. The test checks that the tracker starts empty (`ssh_sftp.rs:1438`) and checks `INVALID_FREES` after teardown (`1542–1547`), but never asserts or classifies remaining `ALLOCATIONS`.

   **Fix:** make the exercised C allocation/free paths use a compatible allocator family, or change the test so its allocator is valid for every exercised path; then snapshot/check publickey-stage ownership separately. Do not interpret the current post-teardown map as a leak count. **If skipped:** this test invokes undefined or platform-dependent allocator behavior, and pointer reuse can make the address-only tracker produce false results.

## Regression behavior and accepted ownership changes

- `publickey.c:182–185` transfers the received packet to its caller and clears the receive pointer/length. This matches upstream [commit 86301ab5](https://github.com/libssh2/libssh2/commit/86301ab514a572e42c36d50a7ae4999f7f3e1702) and prevents cleanup from freeing the transferred buffer twice.
- `publickey.c:996–998` zeroes a newly grown list row before parsing. This matches upstream [commit a9758da](https://github.com/libssh2/libssh2/commit/a9758da45a52bc8c630ec9493804d0c6ea30b24a) and fixes the earlier uninitialized cleanup-pointer issue.
- The runtime fixture sends protocol version 1, then comment lengths `0xffffffff` and `1` without comment bytes (`publickey-subsystem.py:30–37`). The client receives the expected `LIBSSH2_ERROR_OUT_OF_BOUNDARY` and `LIBSSH2_ERROR_BUFFER_TOO_SMALL` (`ssh_sftp.rs:1510–1529`) and cleans up without callback-invalid frees. The full local SSH/SFTP integration runner passed. A forced-rebuild negative control in a scratch copy with the row-zeroing removed failed with 18 invalid frees, confirming the regression test detects the original cleanup bug.
- This exercises malformed **v1 comment** behavior only; it does not cover the v2 count, v2 attribute leak, or oversized outer frame findings above.

## Upstream comparison and integration recommendation

The three listed follow-up changes are correctly reflected in the vendored source. Current upstream `RELEASE-NOTES` also list the missing frame cap, attribute-count overflow fix, v2 attribute leak fix, and pointer-check rewrite. The four earlier SFTP, OpenSSL, publickey, and transport patches reviewed in the prior report remain the recorded base set; this follow-up does not edit the SFTP or transport code.

No `libssh2_publickey_*` calls were found under `apps/` or outside the new feasibility test. The current MRW app therefore does not reach these publickey-subsystem findings through its call graph, so the vendor patchset is fit for local integration into the current app scope. Do not describe the vendor tree as generally safe for publickey-subsystem use, or enable that API for untrusted peers, until findings 1–3 are fixed; fix the allocator harness before relying on it for ownership/leak evidence. No regression was found in the previously reviewed SFTP or EtM paths.

## Not checked

No 32-bit runtime reproduction, malformed v2 packet runtime test, or production SSH server was used. The temporary allocation instrumentation was not committed and does not establish behavior on other allocator implementations or platforms.
