#!/usr/bin/env python3
"""Observe real macOS audio changes during TailKitty's live follow benchmark."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

SCRIPTS = Path(__file__).resolve().parent
APP = SCRIPTS.parent / "dist/TailKitty.app/Contents/MacOS/TailKitty"


def capture(seconds, tmp):
    watcher = tmp / "output-watch"
    subprocess.run(["xcrun", "clang", "-fobjc-arc", "-fblocks", "-O2",
                    SCRIPTS / "macos-output-watch.m", "-framework", "Foundation",
                    "-framework", "CoreAudio", "-framework", "IOKit", "-o", watcher],
                   check=True)
    # A file lets the observer keep flushing even during a burst of callbacks.
    log = tmp / "events.jsonl"
    with log.open("wb") as out:
        proc = subprocess.Popen([watcher, str(seconds + 60)], stdout=out)
        try:
            deadline = time.monotonic() + 10
            while b"\n" not in log.read_bytes():
                if proc.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError("未收到设备监听起始快照")
                time.sleep(.05)
            if json.loads(log.read_bytes().splitlines()[0])["source"] != "start":
                raise RuntimeError("设备监听起始快照无效")
            print(f"开始 {seconds} 秒跟随测试，期间会播放轻声。请在跟随过程中断开并重新连接待测设备。", flush=True)
            raw = subprocess.check_output([APP, f"--follow-bench-secs={seconds}",
                                           "--follow-bench-live-audio"], timeout=seconds + 45)
        finally:
            proc.terminate()  # SIGTERM lets the observer flush the end snapshot.
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise RuntimeError("设备监听未能正常结束")
    return json.loads(raw), [json.loads(line) for line in log.read_bytes().splitlines()]


def window(times, start, end):
    # Count submissions in [start, end). Retain full gaps crossing the event
    # or a window edge, even if the window itself contains zero submissions.
    if end <= start:
        return None
    frames = sum(start <= t < end for t in times)
    gaps = (b - a for a, b in zip(times, times[1:]) if a < end and b > start)
    return {"duration_ms": end - start, "frames": frames,
            "fps": frames * 1000 / (end - start), "max_gap_ms": max(gaps, default=None)}


def cycle(changes, hinted):
    # Count changes only attest to the transport class, never device identity.
    baseline = None
    for before, after in changes:
        if after < before and baseline is None:
            baseline = before
        elif baseline is not None and after >= baseline:
            return "complete"
    return "incomplete" if changes or hinted else "none"


def analyze(follow, watch):
    if not follow.get("live_audio") or "audio_switches" in follow:
        raise ValueError("请使用支持 --follow-bench-live-audio 的最新 macOS 包")
    start = follow["start_uptime_ms"]
    active = follow["active_chase"]
    duration = active["elapsed_secs"] * 1000
    times = follow["submit_times_ms"]
    if (len(times) < 2 or len(times) != active["submitted_frames"] or
            not 0 <= times[0] <= times[-1] <= duration or
            any(b < a for a, b in zip(times, times[1:]))):
        raise ValueError("窗口提交时间不完整或顺序异常")
    if (not watch or watch[0]["source"] != "start" or watch[-1]["source"] != "end"
            or watch[0]["macos_uptime_ms"] > start
            or watch[-1]["macos_uptime_ms"] < start + duration):
        raise ValueError("设备监听未完整覆盖跟随测试")

    events, bluetooth, usb = [], [], []
    prev_bt = prev_usb = None
    switches = device_events = 0
    bt_hint = usb_hint = False
    for index, row in enumerate(watch):
        t = row["macos_uptime_ms"] - start
        outputs = row["outputs"]
        bt = None if outputs is None else sum(outputs.get(k, 0) for k in ("bluetooth", "bluetooth_le"))
        ports = row["usb_audio_interfaces"]
        bt_change = bt is not None and prev_bt is not None and bt != prev_bt
        usb_change = ports is not None and prev_usb is not None and ports != prev_usb
        if 0 <= t < duration:
            # A default change alone cannot establish removal or reconnection.
            if bt_change:
                bluetooth.append((prev_bt, bt))
            if usb_change:
                usb.append((prev_usb, ports))
            # Endpoint replacement in one snapshot or an interface notice
            # alone cannot establish a disappearance followed by a return.
            changed = set(row.get("appeared", {})) | set(row.get("disappeared", {}))
            bt_hint |= bool(changed & {"bluetooth", "bluetooth_le"})
            usb_hint |= bool(row.get("notified_interfaces"))
            device_change = bool(bt_change or usb_change or changed or row.get("notified_interfaces"))
            device_events += device_change
            switches += bool(row["default_changed"])
            if device_change or row["default_changed"]:
                events.append({"watch_index": index, "elapsed_ms": t, "source": row["source"],
                               "default_changed": row["default_changed"],
                               "bluetooth_outputs": [prev_bt, bt], "usb_interfaces": [prev_usb, ports],
                               "before": window(times, max(0, t - 1000), t),
                               "after": window(times, t, min(t + 1000, duration))})
        if bt is not None:
            prev_bt = bt
        if ports is not None:
            prev_usb = ports

    audio = follow["live_audio"]
    summary = {
        "overall": window(times, 0, duration),
        "missed_refresh_deadlines": active["missed_refresh_deadlines"],
        "event_count": len(events),
        "device_event_count": device_events,
        "bluetooth_output_cycle": cycle(bluetooth, bt_hint),
        "usb_interface_cycle": cycle(usb, usb_hint),
        "default_output_switches": switches,
        "watch_complete": all(r["coreaudio_listeners"] and r["usb_listeners"]
                              and r["outputs"] is not None and r["usb_audio_interfaces"] is not None
                              and r["default_output"] != "unavailable" for r in watch),
        "audio_watcher_registered": audio["watcher_registered"],
        "audio_triggers": len(audio["trigger_times_ms"]),
        "audio_acknowledgements": len(audio["acknowledgements"]),
        "audio_open_failures": audio["open_failures"],
        "audio_dropped_commands": audio["dropped_commands"],
    }
    return {"summary": summary, "events": events, "follow": follow, "watch": watch}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=30, help="测试秒数，1–120，默认 30")
    parser.add_argument("--output", type=Path, default=Path("macos-audio.json"))
    args = parser.parse_args()
    if not 1 <= args.seconds <= 120:
        parser.error("--seconds 必须为 1–120 的整数")
    if sys.platform != "darwin" or not APP.is_file():
        parser.error("请在 macOS 上先构建 dist/TailKitty.app")
    with tempfile.TemporaryDirectory() as temp:
        report = analyze(*capture(args.seconds, Path(temp)))
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    print(json.dumps(report["summary"], indent=2))
    print(f"报告已保存到 {args.output}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.SubprocessError, ValueError, RuntimeError, KeyError) as exc:
        sys.exit(f"联测失败，{exc}")
