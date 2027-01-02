#!/usr/bin/env python3
"""Review direct crate/native privilege boundaries; rustc enforces actual unsafe code."""
from __future__ import annotations

import argparse
from collections import Counter
from dataclasses import dataclass
import json
from pathlib import Path
import plistlib
import re
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
CORE = "workspace-core"
DESKTOP = "workspace-desktop"
HELPER = "rdp-helper"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
MAC = 'cfg(target_os = "macos")'
CRATES = {name: f"crates/{name}" for name in (CORE, DESKTOP, HELPER)}


def dep(name, target=None, kind=None, features=(), defaults=True):
    return (name, target, kind, frozenset(features), defaults)


# Direct dependency identity, target, kind and effective features from Cargo
# metadata. Review deliberate changes to this list alongside the service boundary.
DEPENDENCIES = {
    CORE: {
        dep("portable-pty"), dep("sha2"), dep("tempfile"), dep("vt100"),
        dep("argon2", features=("zeroize",), defaults=False),
        dep("ring", features=("alloc",), defaults=False),
        dep("serde", features=("derive",)), dep("serde_json", features=("raw_value",)), dep("zeroize"),
        dep("libc", "cfg(unix)"),
        dep("windows-sys", "cfg(windows)", features=("Win32_System_SystemInformation",)),
    },
    DESKTOP: {
        dep(CORE), dep("dirs"), dep("gpui", features=("runtime_shaders",)),
        dep("rusqlite", features=("bundled",), defaults=False),
        dep("image", features=("png", "tiff"), defaults=False),
        dep("serde", features=("derive",)), dep("serde_json"), dep("smol"), dep("tempfile"), dep("zeroize"),
        dep("block2", MAC), dep("objc2", MAC),
        dep("objc2-foundation", MAC, features=("std", "NSBundle", "NSError", "NSString", "NSURL"), defaults=False),
        dep("cc", MAC, "build"),
    },
    HELPER: {dep("ironrdp-graphics"), dep("cc", kind="build")},
}

ENTITLEMENTS = {
    "scripts/MacRemoteWorkspace.entitlements": {},
    "scripts/RdpAudio.entitlements": {"com.apple.security.device.audio-input": True},
}


def metadata(root: Path) -> dict:
    result = subprocess.run(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version=1"],
        cwd=root, stdout=subprocess.PIPE, check=True,
    )
    return json.loads(result.stdout.decode("utf-8"))


def read_toml(path: Path) -> dict:
    with path.open("rb") as file:
        return tomllib.load(file)


def graph_errors(root: Path, data: dict) -> list[str]:
    errors = []
    packages = {p["name"]: p for p in data["packages"]}
    if set(packages) != set(CRATES) or set(data["workspace_members"]) != {p["id"] for p in packages.values()}:
        errors.append("Cargo workspace membership changed. Review crate responsibilities in scripts/check-architecture.py.")
    for owner, package in packages.items():
        if owner not in CRATES:
            continue
        manifest = Path(package["manifest_path"]).resolve()
        if manifest != (root / CRATES[owner] / "Cargo.toml").resolve():
            errors.append(f"{owner}: unexpected manifest path {manifest.name}; check the reviewed workspace graph.")
        for d in package["dependencies"]:
            name = d["name"]  # Cargo resolves aliases/workspace inheritance into real package names.
            label = f"{CRATES[owner]}/Cargo.toml [{d['kind'] or 'normal'} / {d['target'] or 'all'}] {d.get('rename') or name}"
            shape = dep(name, d["target"], d["kind"], d["features"], d["uses_default_features"])
            if shape not in DEPENDENCIES[owner] or d.get("optional"):
                errors.append(f"{label}: unreviewed dependency {name} (direction, target, kind or features). Keep GPUI in desktop, transport/credential policy in core, and RDP as an isolated helper.")
            if name in CRATES:
                if d["source"] is not None or not d.get("path") or Path(d["path"]).resolve() != (root / CRATES[name]).resolve():
                    errors.append(f"{label}: workspace dependency {name} must resolve to its reviewed local crate.")
            elif d.get("path") or d["source"] != REGISTRY:
                errors.append(f"{label}: unreviewed dependency source; use the reviewed locked registry or request explicit review.")
    return errors


def manifest_errors(root: Path) -> list[str]:
    errors = []
    if read_toml(root / "Cargo.toml").get("workspace", {}).get("lints") != {"rust": {"unsafe_code": "deny"}}:
        errors.append("Cargo.toml workspace lints changed: unsafe_code must be deny; exceptions are explicit in native/test scopes.")
    for member in CRATES.values():
        if read_toml(root / member / "Cargo.toml").get("lints") != {"workspace": True}:
            errors.append(f"{member}/Cargo.toml: inherit workspace lints; do not weaken compiler unsafe-code enforcement.")
    return errors


def entitlement_errors(root: Path) -> list[str]:
    errors = []
    files = {path.relative_to(root).as_posix() for directory in ("scripts", "crates", "Resources")
             for path in (root / directory).rglob("*.entitlements")
             if path.is_file() and "target" not in path.relative_to(root).parts}
    if files != set(ENTITLEMENTS):
        errors.append("macOS entitlement files changed: review each privilege before adding a signing capability.")
    for path, expected in ENTITLEMENTS.items():
        with (root / path).open("rb") as file:
            actual = plistlib.load(file)
        if not isinstance(actual, dict) or set(actual) != set(expected) or any(actual[k] is not expected[k] for k in actual):
            errors.append(f"{path}: entitlement drift. Keep no general runtime exceptions; only validated RDP microphone consent uses audio-input.")
    return errors


# Only inspect Rust attributes, not arbitrary words such as 'unsafe' in strings,
# docs, or comments. Rustc's workspace unsafe_code lint checks actual operations.
# This deliberately small lexical scanner recognizes Rust comments, string/char
# literals, raw strings, and attribute delimiters; it is not a Rust AST or sandbox.
TOKEN = re.compile(
    r'\s+|//[^\n]*|/\*|(?:br|cr|r)(?P<hash>#{0,255})"|'
    r'(?:b|c)?"(?:\\.|[^"\\])*"|'
    r"(?:b)?'(?:\\(?:u\{[^}]*\}|x[0-9A-Fa-f]{2}|.)|[^'\\\n])'|"
    r'r#[A-Za-z_][A-Za-z0-9_]*|[A-Za-z_][A-Za-z0-9_]*|::|.',
    re.DOTALL,
)


@dataclass(frozen=True)
class Token:
    text: str
    line: int


def rust_tokens(source: str) -> list[Token]:
    tokens = []
    index = 0
    line = 1
    while index < len(source):
        match = TOKEN.match(source, index)
        value = match.group()
        end = match.end()
        if value == "/*":
            depth = 1
            while depth and end < len(source):
                if source.startswith("/*", end):
                    depth += 1
                    end += 2
                elif source.startswith("*/", end):
                    depth -= 1
                    end += 2
                else:
                    end += 1
            if depth:
                raise ValueError("unclosed Rust block comment")
        elif match.group("hash") is not None:
            closing = '"' + match.group("hash")
            close = source.find(closing, end)
            if close == -1:
                raise ValueError("unclosed Rust raw string")
            end = close + len(closing)
            tokens.append(Token(source[index:end], line))
        elif not value.isspace() and not value.startswith("//"):
            tokens.append(Token(value.removeprefix("r#"), line))
        line += source.count("\n", index, end)
        index = end
    return tokens


def token_text(source: str) -> tuple[str, ...]:
    return tuple(token.text for token in rust_tokens(source))


@dataclass(frozen=True)
class ExceptionRule:
    # Exact attribute, with a file-top, preceding or following scope anchor.
    attr: str
    before: str = ""
    after: str = ""
    top: bool = False

    def matches(self, body, preceding, following) -> bool:
        left = token_text(self.before)
        right = token_text(self.after)
        return (body == token_text(self.attr)
                and (not self.top or not preceding)
                and (not left or preceding[-len(left):] == left)
                and (not right or following[:len(right)] == right))


def inner(reason):
    return ExceptionRule(f'#![allow(unsafe_code, reason = "{reason}")]', top=True)


def outer(reason, anchor):
    return ExceptionRule(f'#[allow(unsafe_code, reason = "{reason}")]', after=anchor)


EXCEPTIONS = {
    f"crates/{CORE}/src/sftp.rs": [inner("OpenSSH child process group cleanup")],
    f"crates/{CORE}/src/ssh.rs": [inner("OpenSSH FIFO secret handling, child cleanup and nonblocking I/O")],
    f"crates/{CORE}/src/terminal.rs": [inner("PTY, serial device and process lifecycle adapters")],
    f"crates/{CORE}/src/tunnel.rs": [inner("OpenSSH tunnel child process group cleanup")],
    f"crates/{CORE}/src/vault.rs": [
        inner("Keychain FFI and existing secret zeroization"),
        ExceptionRule('#![allow(unsafe_op_in_unsafe_fn, reason = "Existing macOS Security and Core Foundation FFI adapter")]',
                      before='#[cfg(target_os = "macos")] mod platform {'),
    ],
    f"crates/{CORE}/src/ai/on_device.rs": [outer("Signed on-device helper process I/O and cleanup", "mod mac {")],
    f"crates/{CORE}/tests/terminal_load.rs": [
        outer("Test-only getrusage of this process", "fn usage("),
        outer("Test-only signal-zero probe of owned shell PID", "fn verify_closed("),
    ],
    f"crates/{DESKTOP}/src/rdp_window/clipboard.rs": [outer("Bounded main-thread macOS pasteboard bridge", "mod pasteboard {")],
    f"crates/{DESKTOP}/src/rdp_window/options.rs": [outer("Main-thread PDF print review bridge", "pub(super) fn options_bar(")],
    f"crates/{DESKTOP}/src/replay.rs": [outer("Test-only waitpid verifies owned child cleanup", "fn quit_waits_for_the_stalled_helper_to_be_reaped(")],
    f"crates/{DESKTOP}/src/updater.rs": [inner("Objective-C Sparkle bridge")],
    f"crates/{HELPER}/src/main.rs": [outer("Isolated RDP helper live entry-point FFI", "fn main(")],
}


def is_downgrade(body):
    for index, value in enumerate(body[:-1]):
        if value not in {"allow", "warn", "expect"} or body[index + 1] != "(":
            continue
        if any(lint in body for lint in ("unsafe_code", "unsafe_op_in_unsafe_fn", "warnings")):
            return True
        if any(body[i:i+3] in {("clippy", "::", "all"), ("clippy", "::", "restriction")}
               for i in range(len(body) - 2)):
            return True
    return False


def attribute_errors(path: str, source: str, exceptions=None) -> list[str]:
    errors = []
    rules = EXCEPTIONS.get(path, []) if exceptions is None else exceptions
    tokens = rust_tokens(source)
    words = tuple(token.text for token in tokens)
    used = Counter()
    for index, word in enumerate(words):
        if word != "#":
            continue
        start = index + 1
        if start < len(words) and words[start] == "!":
            start += 1
        if start >= len(words) or words[start] != "[":
            continue
        depth, end = 1, start + 1
        while depth and end < len(words):
            depth += (words[end] == "[") - (words[end] == "]")
            end += 1
        if depth:
            raise ValueError(f"{path}:{tokens[index].line}: incomplete Rust attribute")
        body = words[index:end]
        if not is_downgrade(body):
            continue
        rule = next((rule for rule in rules if rule.matches(body, words[:index], words[end:])), None)
        if rule is None or used[rule]:
            errors.append(f"{path}:{tokens[index].line}: unreviewed native/blanket lint suppression. Keep unsafe in the existing reviewed boundary, or request an explicit exception with a safety rationale.")
        else:
            used[rule] += 1
    for rule in rules:
        if not used[rule]:
            errors.append(f"{path}: reviewed exception missing or moved: {rule.attr}. Remove obsolete policy entries or review a deliberate scope change.")
    return errors


def rust_attribute_errors(root: Path) -> list[str]:
    errors = []
    files = {path.relative_to(root).as_posix(): path for path in (root / "crates").rglob("*.rs")
             if "target" not in path.relative_to(root).parts}
    for path, file in files.items():
        errors.extend(attribute_errors(path, file.read_text(encoding="utf-8")))
    for path in set(EXCEPTIONS) - set(files):
        errors.append(f"{path}: missing reviewed native exception source; update the policy deliberately.")
    return errors


def check(root: Path) -> list[str]:
    return graph_errors(root, metadata(root)) + manifest_errors(root) + entitlement_errors(root) + rust_attribute_errors(root)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    try:
        errors = check(args.root.resolve())
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError, plistlib.InvalidFileException) as exc:
        print(f"Architecture check could not validate the source/configuration: {exc}", file=sys.stderr)
        return 1
    if errors:
        for error in errors:
            print(f"Architecture violation: {error}", file=sys.stderr)
        return 1
    print("Architecture checks passed: crate graph, compiler FFI exceptions and macOS entitlements")
    return 0


if __name__ == "__main__":
    sys.exit(main())
