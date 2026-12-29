#!/usr/bin/env python3
"""Measure the desktop renderer and identify its frames in a single-window SCStream."""
import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

from match_frames import analyze

HERE = Path(__file__).resolve().parent
BASE = runpy.run_path(str(HERE.parent / "bench-macos-follow.py"))
PREVIOUS_DISPLAY_GAP_MS = 31.80


def compile_probes(work, mouse):
    cc = ["xcrun", "clang", "-O2", "-Wall", "-Wextra", "-Werror"]
    display = work / "pet-display"
    subprocess.run(cc + [
        "-fobjc-arc", "-fblocks", "-mmacosx-version-min=14.2", HERE / "pet-display.m",
        "-framework", "AppKit", "-framework", "CoreGraphics", "-framework", "Foundation",
        "-framework", "ScreenCaptureKit", "-framework", "CoreMedia", "-framework", "CoreVideo",
        "-o", display,
    ], check=True)
    subprocess.check_output([display, "--self-test"])
    if subprocess.run([display, "--preflight"], stdout=subprocess.DEVNULL).returncode:
        raise SystemExit("This terminal needs Screen Recording permission to observe the pet window.")
    if mouse:
        subprocess.run(cc + [
            "-std=c11", HERE / "mouse-hid.c", "-framework", "IOKit",
            "-framework", "CoreFoundation", "-o", work / "mouse-hid",
        ], check=True)


def stop(child):
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=4)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()


def launch(stack, path, cmd):
    output = stack.enter_context(path.open("wb"))
    log = stack.enter_context(path.with_suffix(".log").open("wb"))
    child = subprocess.Popen(cmd, stdout=output, stderr=log)
    stack.callback(stop, child)
    return child


def wait_line(proc, path, prefix, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        for line in path.read_text().splitlines(keepends=True):
            if line.startswith(prefix) and line.endswith("\n"):
                return line.strip()
        if proc.poll() is not None:
            break
        time.sleep(.025)
    raise RuntimeError(f"Missing {prefix!r} from {path}. Check permissions and window availability.")


def observe(args, species, work, path):
    path.mkdir()
    with ExitStack() as stack:
        if args.mouse:
            hid = launch(stack, path / "hid.jsonl", [work / "mouse-hid", str(args.seconds + 45)])
            first = json.loads(wait_line(hid, path / "hid.jsonl", "{"))
            if first.get("type") != "ready" or first.get("devices") != 1:
                raise RuntimeError(f"Need one authorized external USB or Bluetooth mouse. {first}")
            print("请持续移动外接鼠标，沿大椭圆匀速移动，避免碰到屏幕边缘、点击或使用触控板。", flush=True)
            wait_line(hid, path / "hid.jsonl", '{"type":"move"', timeout=20)
        app = launch(stack, path / "app.json", [
            args.binary, f"--follow-bench-secs={args.seconds}", f"--follow-bench-species={species}",
            "--follow-bench-mouse" if args.mouse else "--follow-bench-display",
        ])
        window = wait_line(app, path / "app.log", "PET_WINDOW ").split()[1]
        screen = launch(stack, path / "display.json", [
            work / "pet-display", "--observe", str(app.pid), window, str(min(120, args.seconds + 18)),
        ])
        wait_line(screen, path / "display.log", "READY")
        if app.wait(timeout=args.seconds + 25):
            raise RuntimeError((path / "app.log").read_text())
        time.sleep(.25)
        stop(screen)
        if screen.returncode:
            raise RuntimeError((path / "display.log").read_text())
    report = json.loads((path / "app.json").read_text())
    stream = json.loads((path / "display.json").read_text())
    if stream["pid"] != app.pid or stream["window_id"] != int(window):
        raise RuntimeError("Display probe attached to wrong process or panel")
    events = [json.loads(line) for line in (path / "hid.jsonl").read_text().splitlines()] if args.mouse else None
    result = analyze(report, stream, events)
    (path / "analysis.json").write_text(json.dumps(result, indent=2) + "\n")
    return report, result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New directory for raw reports and matched frames")
    parser.add_argument("--binary", type=Path, default=BASE["APP"])
    parser.add_argument("--seconds", type=int, default=60, choices=range(1, 101), metavar="1-100")
    parser.add_argument("--species", choices=BASE["CATS"], help="Run only one character")
    parser.add_argument("--mouse", action="store_true", help="Require physical HID motion and live pointer samples")
    args = parser.parse_args()
    digest = hashlib.sha256(args.binary.read_bytes()).hexdigest()
    args.output.mkdir(parents=True, exist_ok=False)
    summaries = []
    with tempfile.TemporaryDirectory(prefix="paw-follow-") as tmp:
        work = Path(tmp)
        compile_probes(work, args.mouse)
        for species in ([args.species] if args.species else BASE["CATS"]):
            print(f"Testing {species} for {args.seconds} s", flush=True)
            report, result = observe(args, species, work, args.output / species)
            summary = BASE["check"](report, species, args.seconds, digest)
            if args.mouse:
                # Free motion includes turns and pauses. Require measured HID and
                # displayed responses in each second instead of forcing a run pose.
                summary["failed"] = [x for x in summary["failed"] if x != "running"]
                if not all(s["hid_reports"] and s["verified_frames"] for s in result["per_second"]):
                    summary["failed"].append("physical_motion")
            if not result["verified_frames"] or result["match_rate"] < .95:
                summary["failed"].append("insufficient_display_matches")
            adjacent = result["consecutive_display_gaps_ms"]
            if not adjacent["count"] or adjacent["max"] >= PREVIOUS_DISPLAY_GAP_MS:
                summary["failed"].append("consecutive_display_gap")
            summary.update({k: result[k] for k in (
                "input_source", "matched_frames", "verified_frames", "match_rate",
                "input_to_display_ms", "display_gaps_ms", "consecutive_display_gaps_ms",
            )})
            summaries.append(summary)
            (args.output / "summary.json").write_text(json.dumps(summaries, indent=2) + "\n")
            print(f"{species}  {summary['fps']:.4f} FPS  {summary['missed']} missed  "
                  f"max gap {summary['max_gap_ms']:.2f} ms  matched {result['match_rate']:.2%}  "
                  f"display gap (ms) {adjacent['max']}  latency (ms) {result['input_to_display_ms']}  "
                  f"{', '.join(summary['failed']) or 'PASS'}", flush=True)
    return int(any(s["failed"] for s in summaries))


if __name__ == "__main__":
    raise SystemExit(main())
