#!/usr/bin/env python3
"""Verify consecutive 60 Hz tracking runs against actual macOS submission timestamps."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import subprocess

APP = Path(__file__).resolve().parents[1] / "dist/TailKitty.app/Contents/MacOS/TailKitty"
CATS = ("black-cat", "orange-cat", "cow-cat")
PREVIOUS_MAX_GAP_MS = 25.64


def check(report, species, seconds, digest):
    chase = report["active_chase"]
    timestamps = report["submit_times_ms"]
    by_second = Counter(int(t // 1000) for t in timestamps)
    counts = [by_second[i] for i in range(seconds)]
    target = seconds * 60
    max_gap = max((b - a for a, b in zip(timestamps, timestamps[1:])), default=float("inf"))
    checks = {
        "species": report["species_id"] == species,
        "binary": report["provenance"]["exe_sha256"] == digest,
        "duration": seconds <= chase["elapsed_secs"] < seconds + 1 / 60,
        "target": chase["target_hz"] == 60 and chase["expected_frames_at_target"] == target,
        "running": report["run_frames"] == target,
        "submitted": chase["attempted_frames"] == chase["submitted_frames"] == len(timestamps) == target,
        "order": all(a < b for a, b in zip(timestamps, timestamps[1:])),
        "every_second": all(count == 60 for count in counts),
        "deadlines": chase["missed_refresh_deadlines"] == 0,
        "max_gap": max_gap < PREVIOUS_MAX_GAP_MS and abs(max_gap - report["longest_gap_ms"]) < 1e-6,
    }
    return {
        "species": species,
        "frames_per_second": counts,
        "submitted": chase["submitted_frames"],
        "fps": chase["measured_hz"],
        "missed": chase["missed_refresh_deadlines"],
        "p99_ms": report["submit_intervals"]["p99_us"] / 1000,
        "max_gap_ms": report["longest_gap_ms"],
        "failed": [name for name, passed in checks.items() if not passed],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New directory for reports and submission timestamps")
    parser.add_argument("--seconds", type=int, default=60, choices=range(1, 121), metavar="1-120")
    parser.add_argument("--binary", type=Path, default=APP)
    args = parser.parse_args()
    binary = args.binary.resolve()
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    args.output.mkdir(parents=True, exist_ok=False)
    results = []
    for species in CATS:
        print(f"Testing {species} for {args.seconds} s", flush=True)
        raw = subprocess.check_output(
            [binary, f"--follow-bench-secs={args.seconds}", f"--follow-bench-species={species}"],
            timeout=args.seconds + 45,
        )
        (args.output / f"{species}.json").write_bytes(raw)
        result = check(json.loads(raw), species, args.seconds, digest)
        results.append(result)
        (args.output / "summary.json").write_text(json.dumps(results, indent=2) + "\n")
        print(f"{species}  {result['submitted']} frames  {result['fps']:.4f} FPS  "
              f"{result['missed']} missed  max gap {result['max_gap_ms']:.2f} ms  "
              f"{', '.join(result['failed']) or 'PASS'}", flush=True)
    return int(any(result["failed"] for result in results))


if __name__ == "__main__":
    raise SystemExit(main())
