"""Join app submissions to first WindowServer samples. IDs are one-based row numbers.

Manual input is a temporal HID correlation. Neither mode measures panel scanout.
"""
from bisect import bisect_left, bisect_right
from collections import Counter, defaultdict
from math import isfinite


def _stats(values):
    # Same nearest-index convention as paw-app's compute_stats.
    xs = sorted(values)
    result = {"count": len(xs), "max": xs[-1] if xs else None}
    for q in (50, 95, 99):
        result[f"p{q}"] = xs[(q * (len(xs) - 1) + 50) // 100] if xs else None
    return result


def _key(row):
    k = tuple(row.get(f) for f in ("width", "height", "count", "sum_x", "sum_y"))
    if all(type(n) is int and n >= 0 for n in k) and min(k[:3]) > 0:
        return k


def _display_index(display):
    # ScreenCaptureKit's display ticks and IOHID use Mach absolute time.
    offset = display["clock_start"]["offset_ms"]
    drift = display["clock_end"]["offset_ms"] - offset
    scale = display["numer"] / display["denom"] / 1e6
    if not (isfinite(offset) and abs(drift) <= 0.1 and scale > 0):
        raise ValueError("Inconsistent Mach / uptime clock anchors")
    index = defaultdict(list)
    prev, last = None, 0
    for i, row in enumerate(display["frames"], 1):
        if row["status"] != 0 or not row.get("display_ticks"):
            continue
        t = row["display_ms"]
        expected = row["display_ticks"] * scale + offset
        key = _key(row)
        # Remove repeated captures before applying time windows, including
        # repetitions of a pre-run frame that extend into the measured run.
        identity = (key, row.get("screen_rect"))
        if not (isfinite(t) and t >= last and abs(t - expected) <= 0.001):
            raise ValueError(f"Invalid display clock at row {i}")
        if t == last and identity != prev:
            raise ValueError(f"Conflicting display rows at {t} ms")
        last = t
        if key and identity != prev:
            index[key].append((t, i))
        prev = identity
    return index, offset


def _match(observations, index):
    candidates, uses = {}, Counter()
    previous = 0
    for i, obs in enumerate(observations, 1):
        t, done = obs["submit_start_ms"], obs["submit_done_ms"]
        if not (previous <= t <= done and isfinite(done)):
            raise ValueError(f"Invalid submission clock at row {i}")
        previous = done
        rows = index.get(_key(obs), ())
        options = rows[bisect_left(rows, (t,)):bisect_right(rows, (done + 100, float("inf")))]
        uses.update(j for _, j in options)
        if len(options) == 1:
            candidates[i] = options[0]
    # A unique edge is still unsafe if another observation can claim its
    # display row, or if it contradicts the order of any other unique edge.
    pairs = [(i, t, j) for i, (t, j) in candidates.items() if uses[j] == 1]
    rejected = set()
    for direction in (1, -1):
        high = float("-inf")
        for i, _, j in pairs[::direction]:
            if direction * j <= high:
                rejected.add(i)
            high = max(high, direction * j)
    return {i: (t, j) for i, t, j in pairs if i not in rejected}


def _reports(hid, offset, start, end):
    if not hid or hid[0].get("type") != "ready" or hid[0].get("access") != "granted":
        raise ValueError("Missing IOHID permission or ready record")
    status = "motion" if len(hid) > 2 else "no_physical_input"
    if (hid[-1].get("type") != "done" or hid[-1].get("count") != len(hid) - 2
            or hid[-1].get("status") != status):
        raise ValueError("Incomplete IOHID capture")
    if any(r.get("devices") != 1 for r in (hid[0], hid[-1])):
        raise ValueError("Expected exactly one external mouse")
    if any(r.get("type") != "move" for r in hid[1:-1]):
        raise ValueError("Unexpected IOHID record")
    times = [r["uptime_ms"] + offset for r in hid]
    if not times[0] <= start < end <= times[-1] or any(
        not a < b for a, b in zip(times, times[1:])
    ):
        raise ValueError("IOHID clock or capture interval mismatch")
    return [t for t in times[1:-1] if start <= t < end]


def analyze(app, display, hid=None):
    """Return per-frame evidence and millisecond distributions, with no pass threshold."""
    source = app["input_source"]
    live = source == "system-pointer"
    if source not in ("synthetic", "system-pointer") or live != (hid is not None):
        raise ValueError("Inconsistent app and IOHID input sources")
    obs = app["observations"]
    chase = app["active_chase"]
    if not obs or len(obs) != chase["submitted_frames"]:
        raise ValueError("Missing submission observations")
    start = app["start_uptime_ms"]
    end = start + 1000 * chase["elapsed_secs"]
    index, offset = _display_index(display)
    pairs = _match(obs, index)
    reports = _reports(hid, offset, start, end) if live else []
    seconds = [{"second": i + 1, "hid_reports": 0, "verified_frames": 0}
               for i in range(int(chase["elapsed_secs"]))]
    for t in reports:
        i = int((t - start) / 1000)
        if i < len(seconds):
            seconds[i]["hid_reports"] += 1

    matches, missing, inputs, firsts, lasts = [], [], [], [], []
    sampled = used = 0
    for i, row in enumerate(obs, 1):
        a, b = row["first_sample_ms"], row["last_sample_ms"]
        sampled_motion = (row["pet_moved"] and a is not None and b is not None
                          and start <= a <= b <= row["submit_start_ms"] <= end)
        sampled += int(sampled_motion)
        if i not in pairs:
            missing.append(i)
            continue
        t, j = pairs[i]
        match = dict(frame_id=i, display_id=j, display_ms=t, verified=False)
        matches.append(match)
        if not sampled_motion:
            match["reason"] = "no_moving_sample"
            continue
        origin = b
        if live:
            # Pair each endpoint with its latest preceding nonzero HID report.
            # Allow 1 microsecond of clock conversion error, never reuse a report.
            x = bisect_right(reports, a + 0.001) - 1
            y = bisect_right(reports, b + 0.001) - 1
            if (x < used or (x == y and b - a > 0.001)
                    or a - reports[x] > 8 or b - reports[y] > 8 or reports[y] > t):
                match["reason"] = "no_fresh_hid"
                continue
            used = y + 1
            origin = reports[y]
            match.update(first_hid_ms=reports[x], last_hid_ms=origin)
        match["verified"] = True
        inputs.append(t - origin)
        firsts.append(t - a)
        lasts.append(t - b)
        k = int((origin - start) / 1000)
        if k < len(seconds):
            seconds[k]["verified_frames"] += 1

    times = [m["display_ms"] for m in matches]
    # Do not interpret a gap spanning a missing submission as a single
    # display interval. Retain the original all-matches metric for auditing.
    consecutive = _stats(
        b["display_ms"] - a["display_ms"]
        for a, b in zip(matches, matches[1:])
        if b["frame_id"] == a["frame_id"] + 1
    )
    return dict(input_source=source, submitted_frames=len(obs), matched_frames=len(matches),
                missing_frames=len(missing), match_rate=len(matches) / len(obs),
                sampled_frames=sampled, verified_frames=len(inputs), hid_reports=len(reports),
                input_to_display_ms=_stats(inputs), first_sample_to_display_ms=_stats(firsts),
                last_sample_to_display_ms=_stats(lasts),
                consecutive_display_gaps_ms=consecutive,
                display_gaps_ms=_stats(b - a for a, b in zip(times, times[1:])),
                per_second=seconds, matches=matches, missing_frame_ids=missing)
