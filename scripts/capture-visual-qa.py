#!/usr/bin/env python3
"""Capture the actual debug GPUI fixture window on a disposable macOS desktop."""
import argparse
import hashlib
import html
import itertools
import json
import math
import os
from pathlib import Path
import platform
import re
import signal
import subprocess
import sys
import tempfile
import time

ROUTES = ("components", "hosts-empty", "hosts-populated", "host-editor", "palette",
          "terminal-empty", "files-disconnected", "pc-library", "network", "settings")
SIZES = {720: 620, 960: 700, 1280: 800, 1440: 900}
MARKER = re.compile(rb"^MRW_VISUAL_QA_READY ([0-9.]+) ([0-9.]+) ([0-9.]+)$")
MAX_LOG = 64 * 1024


def cases(routes, widths, themes, locales):
    for route, width, theme, locale in itertools.product(routes, widths, themes, locales):
        yield {"id": f"{route}-{width}-{theme}-{locale}", "route": route,
               "width": width, "height": SIZES[width], "theme": theme, "locale": locale}


def marker(log, width, height):
    if len(log) > MAX_LOG:
        raise ValueError("excess-fixture-output")
    rows = [match.groups() for line in log.splitlines() if (match := MARKER.fullmatch(line))]
    if not rows:
        return None
    if len(rows) != 1:
        raise ValueError("ambiguous-paint-marker")
    try:
        actual_width, actual_height, scale = map(float, rows[0])
    except ValueError as error:
        raise ValueError("invalid-paint-marker") from error
    if not all(map(math.isfinite, (actual_width, actual_height, scale))) or not 1 <= scale <= 3:
        raise ValueError("invalid-paint-marker")
    if abs(actual_width - width) >= 1 or abs(actual_height - height) >= 1:
        raise ValueError("native-viewport-mismatch")
    return scale


def private_environment(root):
    # No file-system, shell or provider credentials. Only display connection values.
    env = {key: os.environ[key] for key in ("DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "XAUTHORITY")
           if key in os.environ}
    env.update({"HOME": str(root), "TMPDIR": str(root), "XDG_CONFIG_HOME": str(root / "config"),
                "XDG_DATA_HOME": str(root / "data"), "XDG_CACHE_HOME": str(root / "cache"),
                "PATH": "/usr/bin:/bin", "LANG": "en_US.UTF-8", "MRW_VISUAL_QA": "1"})
    return env


def stop_child(child):
    # Our own process group only, never by application name.
    if child.poll() is None:
        try:
            os.killpg(child.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            child.wait(timeout=2)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait(timeout=2)


def png_dimensions(path):
    with path.open("rb") as stream:
        header = stream.read(24)
    if len(header) != 24 or header[:16] != b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR":
        raise ValueError("invalid-png")
    return (int.from_bytes(header[16:20], "big"), int.from_bytes(header[20:24], "big"))


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def capture(case, binary, helper, output):
    result = {**case, "status": "not-tested", "reason": "native-capture-unavailable"}
    # Do not publish partial files, raw app logs or the private profile.
    with tempfile.TemporaryDirectory(prefix="mrw-ui-") as temporary:
        root = Path(temporary)
        image = root / "window.png"
        log_path = root / "app.log"
        env = private_environment(root)
        with log_path.open("wb") as log:
            child = subprocess.Popen([str(binary), "--visual-qa", case["route"], str(case["width"]),
                                      case["theme"], case["locale"]], cwd=root, env=env,
                                     stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.DEVNULL,
                                     start_new_session=True)
            try:
                start = time.monotonic()
                scale = None
                while time.monotonic() - start < 15:
                    if child.poll() is not None:
                        result["reason"] = "fixture-exited-before-paint"
                        return result
                    with log_path.open("rb") as stream:
                        scale = marker(stream.read(MAX_LOG + 1), case["width"], case["height"])
                    if scale is not None:
                        break
                    time.sleep(.05)
                if scale is None:
                    result["reason"] = "paint-timeout"
                    return result
                time.sleep(.5)  # Give WindowServer time to present after GPUI's acknowledgement.
                if child.poll() is not None:
                    result["reason"] = "fixture-exited-before-capture"
                    return result
                observed = subprocess.run([str(helper), str(child.pid), str(case["width"]),
                                           str(case["height"]), str(scale), str(image)],
                                          env=env, stdout=subprocess.DEVNULL,
                                          stderr=subprocess.DEVNULL, timeout=15, check=False)
                if observed.returncode or child.poll() is not None or not image.is_file():
                    return result
                width, height = png_dimensions(image)
                if (width, height) != (round(case["width"] * scale), round(case["height"] * scale)):
                    result["reason"] = "capture-dimension-mismatch"
                    return result
                filename = case["id"] + ".png"
                # Unique output dir, one allowlisted name per case.
                target = output / filename
                target.write_bytes(image.read_bytes())
                result.update(status="captured", reason=None, image=filename, sha256=digest(target),
                              scale=scale, pixel_width=width, pixel_height=height)
                return result
            except ValueError as error:
                result["reason"] = str(error)
                return result
            except subprocess.TimeoutExpired:
                result["reason"] = "native-capture-timeout"
                return result
            finally:
                stop_child(child)


def html_report(report):
    # Local index only. Images are captured artifacts, never generated stand-ins.
    items = []
    for row in report["cases"]:
        name = html.escape(row["id"])
        if row["status"] == "captured":
            filename = html.escape(row["image"], quote=True)
            body = f'<a href="{filename}"><img loading="lazy" src="{filename}" alt="{name}"></a><p>{row["pixel_width"]} × {row["pixel_height"]} pixels · scale {row["scale"]}</p>'
        else:
            body = f'<p>Not tested: {html.escape(row["reason"])}</p>'
        items.append(f"<figure><figcaption>{name}</figcaption>{body}</figure>")
    return ('<!doctype html><meta charset="utf-8"><title>Remote Workspace · Native visual QA</title>'
            '<style>body{font:14px system-ui;margin:24px;background:#f5f5f6;color:#171717}'
            'main{display:grid;gap:12px;grid-template-columns:repeat(auto-fit,minmax(320px,1fr))}'
            'figure{margin:0;background:white;padding:12px;border:1px solid #ddd;border-radius:8px}'
            'img{width:100%;height:auto}figcaption{font-weight:600}</style>'
            f'<h1>Native visual QA · {html.escape(report["commit"][:12])}</h1>'
            f'<p>{html.escape(report["platform"])} · captured {sum(r["status"] == "captured" for r in report["cases"])} of {len(report["cases"])}. '
            'Capture is not a visual pass or interaction/accessibility certification.</p><main>' + "".join(items) + "</main>\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="new output directory; no overwrite")
    parser.add_argument("--commit", required=True, help="actual clean source revision")
    parser.add_argument("--route", action="append", choices=ROUTES)
    parser.add_argument("--width", action="append", type=int, choices=SIZES)
    parser.add_argument("--theme", action="append", choices=("light", "dark"))
    parser.add_argument("--locale", action="append", choices=("en", "vi"))
    parser.add_argument("--attest-disposable", action="store_true",
                        help="trusted debug binary, disposable OS account; never daily-use desktop")
    parser.add_argument("--require-captures", action="store_true")
    args = parser.parse_args()
    if not args.attest_disposable:
        parser.error("Use a disposable account and trusted debug binary, then attest.")
    if not args.binary.is_file() or args.binary.is_symlink() or not re.fullmatch("[0-9a-f]{40}", args.commit):
        parser.error("Use a regular debug binary and actual full source commit.")
    binary = args.binary.resolve()
    requested = list(cases(dict.fromkeys(args.route or ROUTES), dict.fromkeys(args.width or SIZES),
                           dict.fromkeys(args.theme or ("light", "dark")), dict.fromkeys(args.locale or ("en", "vi"))))
    if args.output.exists():
        parser.error("Output directory already exists.")
    args.output.mkdir(parents=True)
    version = platform.mac_ver()[0] if sys.platform == "darwin" else platform.release()
    report = {"schema": 1, "commit": args.commit, "binary_sha256": digest(binary),
              "platform": f"{platform.system()} {version} {platform.machine()}",
              "synthetic_snapshot_only": True, "cases": []}
    with tempfile.TemporaryDirectory(prefix="mrw-capture-tools-") as temporary:
        helper = Path(temporary) / "capture-owned-window"
        unavailable = "macos-window-capture-required"
        if sys.platform == "darwin":
            try:
                source = Path(__file__).with_name("capture-owned-window.swift")
                build = subprocess.run(["/usr/bin/swiftc", "-target", f"{platform.machine()}-apple-macos14.0", "-parse-as-library", str(source), "-o", str(helper)],
                                       timeout=120, check=False)
                unavailable = "capture-helper-build-failed"
                if build.returncode == 0:
                    check = subprocess.run([str(helper), "preflight"], stdin=subprocess.DEVNULL,
                                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15, check=False)
                    unavailable = None if check.returncode == 0 else "windowserver-or-capture-permission-unavailable"
            except (OSError, subprocess.TimeoutExpired):
                unavailable = "capture-helper-unavailable"
        deadline = time.monotonic() + 600
        for case in requested:
            if time.monotonic() >= deadline and unavailable is None:
                unavailable = "capture-matrix-deadline"
            if unavailable:
                result = {**case, "status": "not-tested", "reason": unavailable}
            else:
                try:
                    result = capture(case, binary, helper, args.output)
                except OSError:
                    result = {**case, "status": "not-tested", "reason": "fixture-launch-or-io-unavailable"}
            report["cases"].append(result)
            print(f"{case['id']}: {result['status']}", flush=True)
    (args.output / "manifest.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    (args.output / "index.html").write_text(html_report(report), encoding="utf-8")
    captured = sum(row["status"] == "captured" for row in report["cases"])
    print(f"Captured {captured}/{len(requested)} real fixture windows. Manual review still required.")
    return int(args.require_captures and captured != len(requested))


if __name__ == "__main__":
    sys.exit(main())
