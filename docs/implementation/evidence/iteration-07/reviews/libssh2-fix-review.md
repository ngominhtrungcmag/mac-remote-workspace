# Independent security and correctness review: libssh2 fix

Reviewed on 2026-10-28 against the uncommitted worktree at
/Users/ngominhtrung/orca/workspaces/mac-remote-workspace/mrw-libssh2-fix.
This review changed only this report.

## What this change does

The two Rust roots patch crates.io libssh2-sys 0.3.3 to a local vendor copy.
The vendor tree adds the four named libssh2 C fixes, with allocator and symbol
names adapted to the published crate source. Rust and SSH2 wrapper versions,
public interfaces, and default features do not change.

## Findings

### Should fix

1. **High: the new publickey error path can hit an uninitialized-list cleanup.**
   In libssh2/src/publickey.c, a first PUBLICKEY response grows the list with
   realloc at lines 960–974. The new truncated-comment guard at lines 990–996
   jumps to err_exit before setting list[0].packet. That cleanup calls
   libssh2_publickey_list_free, whose loop reads p->packet and may free
   p->attrs and p->packet at lines 1240–1245. The initial row therefore
   contains indeterminate pointers on this malformed response. Upstream's
   separate fix for this class is commit
   [a9758da](https://github.com/libssh2/libssh2/commit/a9758da45a52bc8c630ec9493804d0c6ea30b24a),
   which zeroes the current row after the first allocation; CVE-2026-58051
   tracks the issue ([Debian tracker](https://security-tracker.debian.org/tracker/source-package/libssh2)).
   Add that initialization before parsing the first row. The MRW Rust ssh2
   wrapper does not expose the publickey subsystem and the app has no call to
   it, so this is not reachable through today's app call graph; it matters
   before exposing this C API or calling the vendor tree generally safe.

2. **Moderate: the new test checks source text, not exploit behavior.**
   tests/feasibility/tests/libssh2_patchset.rs:8–11 passes if the expected
   snippets occur anywhere in each file. It does not check that a guard runs
   before the unsafe operation, that the failure path is safe, or that a
   crafted packet is rejected. Keep it as a source-presence guard if useful,
   but add malformed-packet/runtime tests before calling the CVEs
   exploit-regression tested. This review ran that test: 1 passed.

3. **Moderate, 32-bit portability: this guard uses untrusted pointer addition.**
   comment_len is read from the server into unsigned long, then added directly
   to listFetch_s at lines 991–992. On 32-bit targets a large length can wrap
   the address calculation and defeat this comparison. Upstream's separate
   [commit 7c8a170](https://github.com/libssh2/libssh2/commit/7c8a170c6dca3cd4cf24de836f43ba1a20e662d5)
   caps variable-length publickey fields at the maximum packet size; use that
   cap or compare bounded remaining lengths before pointer arithmetic. MRW's
   current macOS targets are 64-bit, so this does not block today's builds.

## Provenance and Cargo resolution

I downloaded the published libssh2-sys 0.3.3 archive and verified SHA-256
0f5eb74291e8691cab524a01274a1b1e7742b1a94f29d8b101d8aadc8372c1cd, matching
the checksum from both original Cargo.lock entries and vendor/PATCHES.md.
Comparing the extracted archive to vendor/libssh2-sys-0.3.3 showed exactly
four changed C files (sftp.c, openssl.c, publickey.c, transport.c) and the
new PATCHES.md. The four hunks correspond to the commits recorded there:
[5e477614](https://github.com/libssh2/libssh2/commit/5e4776146552d898b9c0e1b313cd093fa8dc92d0),
[a2ed82d](https://github.com/libssh2/libssh2/commit/a2ed82d40964bbc0d64cd717aa0a5a892117d2e6),
[a13bb6c](https://github.com/libssh2/libssh2/commit/a13bb6c773f0d55ad1628cede57e99803cd898d9),
and [42e33d8](https://github.com/libssh2/libssh2/commit/42e33d81577ed4b95d4b4f6f845e5ee8efe5eeb4).
The SFTP and EtM adaptations preserve the upstream null-after-free behavior;
the EtM bounds check is before the first block decrypt.

Both current Cargo roots resolve libssh2-sys to the vendor path under
default and vendored-openssl features. The two lockfiles correctly drop the
registry source and checksum because path dependencies are not registry
packages. Cargo's lockfile therefore does not integrity-pin the patched files;
their integrity depends on review of the repository changes.

## Build and link evidence

- tests/feasibility: cargo test --locked --no-run passed and linked all test
  executables against the local C source.
- tests/feasibility/tests/libssh2_patchset.rs: 1/1 passed.
- apps/desktop/src-tauri: cargo test --locked --no-run passed and linked its
  Rust test executables against the local C source.
- tests/feasibility/cross-build-x86_64.sh passed. It built x86_64 Mach-O test
  binaries and checked the desktop root for x86_64. The cross test binary has
  no dynamic OpenSSL dependency; OpenSSL is statically bundled in this
  opt-in feature path.
- No integration SSH/SFTP fixture was started and no production server was
  contacted.

The default-feature builds work on this arm64 macOS host. The optional
vendored-openssl cross path works technically, but tests do not clear its
dependency risk: Cargo.lock pins openssl-src 300.6.1+3.6.3. The existing
tests/feasibility/cross-build.md identifies that bundled OpenSSL version as
predating 3.6.5 fixes and says not to treat the cross-build as distribution
security clearance. Recheck and update that dependency before distributing a
binary built with vendored-openssl. The normal native build uses the host
OpenSSL installation, not this Cargo-pinned copy.

One useful distinction: the pristine archive already contains the upstream
EXT_INFO parse-failure checks and packet-length maximum check associated with
CVE-2026-55199 and CVE-2026-55200; those are not absent from this vendor
baseline. Separately, userauth.c still computes username_len + 40, but the
current MRW password-auth path validates username and secret byte limits
before FFI and has boundary tests; this review did not execute those tests.

The pristine archive already includes the SFTP string-buffer parsing from
[commit 2dae302](https://github.com/libssh2/libssh2/commit/2dae3024897e1898d389835151f4e9606227721d)
that fixes CVE-2025-15661; it was confirmed in the unmodified sftp.c. This is
not an additional missing patch.

## Verdict

Fit for local integration into the current desktop app. Resolve finding 1
before exposing the publickey subsystem or calling this a generally safe
libssh2 vendor tree, and add behavioral regression coverage before describing
the four patches as exploit-tested.

Not checked: malformed-packet exploit repros, a 32-bit target, fixture runtime,
full advisory/SBOM review, and signing/notarization.
