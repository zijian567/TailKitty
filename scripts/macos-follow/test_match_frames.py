"""Offline unit tests. No screen capture or input permissions required."""
import json
import unittest

from match_frames import analyze


def sample(n, t):
    return dict(width=32, height=32, count=12, sum_x=n, sum_y=42,
                first_sample_ms=t - 4, last_sample_ms=t - 2, pet_moved=True,
                submit_start_ms=t, submit_done_ms=t + 1)


def frame(n, t, **overrides):
    row = dict(width=32, height=32, count=12, sum_x=n, sum_y=42, status=0,
               display_ms=t, display_ticks=round((t - 0.25) * 1e6), callback_ms=t + 500)
    return {**row, **overrides}


def reports(*times):
    return ([dict(type="ready", devices=1, uptime_ms=500, access="granted")]
            + [dict(type="move", uptime_ms=t - 0.25) for t in times]
            + [dict(type="done", devices=1, uptime_ms=3100, count=len(times),
                    status="motion" if times else "no_physical_input")])


class MatchTests(unittest.TestCase):
    def setUp(self):
        self.app = dict(input_source="synthetic", start_uptime_ms=1000,
                        active_chase=dict(elapsed_secs=2.005, submitted_frames=2),
                        observations=[sample(1, 1100), sample(2, 2200)])
        self.stream = dict(numer=1, denom=1, clock_start=dict(offset_ms=0.25),
                           clock_end=dict(offset_ms=0.25001),
                           frames=[frame(1, 1110), frame(2, 2206)])

    def test_display_time_not_callback_and_original_ids(self):
        self.stream["frames"].insert(0, {"status": 5})
        self.stream["frames"].insert(2, frame(1, 1118))
        result = analyze(self.app, self.stream)
        self.assertEqual([m["display_id"] for m in result["matches"]], [2, 4])
        self.assertEqual(result["display_gaps_ms"]["max"], 1096)
        self.assertEqual(result["input_to_display_ms"]["p95"], 12)
        self.assertEqual(result["first_sample_to_display_ms"]["p99"], 14)
        json.dumps(result, allow_nan=False)

    def test_missing_match_does_not_bridge_two_display_intervals(self):
        self.app["observations"].insert(1, sample(3, 1600))
        self.app["active_chase"]["submitted_frames"] += 1
        result = analyze(self.app, self.stream)
        self.assertEqual(result["missing_frame_ids"], [2])
        self.assertEqual(result["display_gaps_ms"]["max"], 1096)
        self.assertEqual(result["consecutive_display_gaps_ms"]["count"], 0)
        self.assertIsNone(result["consecutive_display_gaps_ms"]["max"])
        self.stream["frames"].insert(1, frame(3, 1610))
        result = analyze(self.app, self.stream)
        self.assertEqual(result["consecutive_display_gaps_ms"]["count"], 2)
        self.assertEqual(result["consecutive_display_gaps_ms"]["max"], 596)

    def test_only_complete_five_field_matches(self):
        for key in ("width", "height", "count", "sum_x", "sum_y", "status"):
            self.stream["frames"][0][key] += 9
            result = analyze(self.app, self.stream)
            self.assertEqual(result["missing_frame_ids"], [1], key)
            self.assertEqual(result["match_rate"], 0.5)
            self.stream["frames"][0][key] -= 9

    def test_accept_only_closed_submit_window(self):
        self.stream["frames"] = [frame(1, 1100), frame(2, 2301)]
        self.assertEqual(analyze(self.app, self.stream)["matched_frames"], 2)
        self.stream["frames"] = [frame(1, 1099), frame(1, 1103), frame(2, 2301.001)]
        # A repeat of the old frame cannot rescue its pre-submit timestamp.
        self.assertEqual(analyze(self.app, self.stream)["missing_frame_ids"], [1, 2])

    def test_ambiguity_and_inversions(self):
        for other, frames in [
            (sample(1, 1105), [frame(1, 1110)]),
            (sample(2, 1105), [frame(2, 1110), frame(1, 1112)]),
            (sample(2, 1105), [frame(1, 1110), frame(3, 1112), frame(1, 1114)]),
        ]:
            self.app["observations"][1] = other
            self.stream["frames"] = frames
            self.assertEqual(analyze(self.app, self.stream)["missing_frame_ids"], [1, 2])

    def test_invalid_clock_and_truncated_app(self):
        self.stream["frames"][0]["display_ms"] += 0.0001
        self.assertEqual(analyze(self.app, self.stream)["verified_frames"], 2)
        self.stream["frames"][0]["display_ticks"] += 100000
        with self.assertRaises(ValueError):
            analyze(self.app, self.stream)
        self.stream["frames"][0] = frame(1, 1110)
        self.app["observations"].pop()
        with self.assertRaises(ValueError):
            analyze(self.app, self.stream)

    def test_no_movement_does_not_create_latency_samples(self):
        self.app["observations"][0]["pet_moved"] = False
        self.app["observations"][1]["first_sample_ms"] = None
        result = analyze(self.app, self.stream)
        self.assertEqual(result["matched_frames"], 2)
        self.assertEqual(result["verified_frames"], 0)
        self.assertIsNone(result["input_to_display_ms"]["max"])

    def test_hid_clock_and_second_coverage(self):
        self.app["input_source"] = "system-pointer"
        result = analyze(self.app, self.stream, reports(900, 1094, 1097, 2196, 2197, 3001))
        self.assertEqual([s["hid_reports"] for s in result["per_second"]], [2, 2])
        self.assertEqual([s["verified_frames"] for s in result["per_second"]], [1, 1])
        self.assertEqual(result["matches"][0]["first_hid_ms"], 1094)
        self.assertEqual(result["input_to_display_ms"]["max"], 13)
        self.assertEqual(result["last_sample_to_display_ms"]["max"], 12)

    def test_missing_stale_future_or_reused_hid(self):
        self.app["input_source"] = "system-pointer"
        for events in [reports(), reports(950, 1087, 2185), reports(1099, 2199), reports(1096)]:
            result = analyze(self.app, self.stream, events)
            self.assertEqual(result["verified_frames"], 0)
            self.assertEqual(result["matches"][0]["reason"], "no_fresh_hid")
        self.app["observations"][1] = sample(2, 1103)
        self.stream["frames"][1] = frame(2, 1112)
        result = analyze(self.app, self.stream, reports(1096, 1098))
        self.assertEqual(result["verified_frames"], 1)

    def test_single_sample_and_sub_microsecond_clock_difference(self):
        self.app["input_source"] = "system-pointer"
        self.app["observations"][0]["first_sample_ms"] = 1098
        result = analyze(self.app, self.stream, reports(1098.0005))
        self.assertEqual(result["verified_frames"], 1)
        self.assertEqual(result["per_second"][1]["verified_frames"], 0)

    def test_no_mixed_or_incomplete_sources(self):
        with self.assertRaises(ValueError):
            analyze(self.app, self.stream, reports(1096))
        self.app["input_source"] = "system-pointer"
        bad_status = reports(1096, 1098)
        bad_status[-1]["status"] = "no_physical_input"
        for events in [None, [], [{"type": "error"}], reports(1097, 1096), reports(1096)[:-1], bad_status]:
            with self.assertRaises(ValueError):
                analyze(self.app, self.stream, events)
        for count in (0, 2):
            events = reports(1096)
            events[0]["devices"] = count
            with self.assertRaises(ValueError):
                analyze(self.app, self.stream, events)


if __name__ == "__main__":
    unittest.main()
