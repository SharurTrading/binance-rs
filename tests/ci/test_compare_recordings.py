# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Offline contracts for comparing two recordings of one run."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest

from scripts.ci import compare_recordings as comparer

PLACED = ("POST algoOrder", '{"algoId":1,"algoStatus":"NEW","price":"0.00","updateTime":1}')
ORDER = '{"e":"ORDER_TRADE_UPDATE","E":1,"o":{"s":"BTCUSDT","x":"NEW","i":7,"ap":"0"}}'
ACCOUNT = '{"e":"ACCOUNT_UPDATE","E":2,"a":{"B":[{"a":"USDT","wb":"5"},{"a":"BNB","wb":"6"}],"m":"ORDER"}}'
RUN = [PLACED, ORDER, ACCOUNT]


def recording(events) -> str:
    """A recording whose replies are (name, text) and whose events are text."""
    return json.dumps({"run": "made-up", "events": [
        {"raw": event} if isinstance(event, str) else {"reply": event[0], "raw": event[1]} for event in events]})


def compare(old, new, *options):
    """The exit code, what was printed, and what went wrong."""
    out, err = StringIO(), StringIO()
    with tempfile.TemporaryDirectory() as folder:
        paths = [Path(folder, name) for name in ("old.json", "new.json")]
        for path, text in zip(paths, (old, new)):
            path.write_text(text if isinstance(text, str) else recording(text), encoding="utf-8")
        with redirect_stdout(out), redirect_stderr(err):
            code = comparer.main([*map(str, paths), *options])
    return code, out.getvalue().splitlines(), err.getvalue()


class CompareTests(unittest.TestCase):
    def assert_reports(self, new, *expected, old=None):
        code, lines, _ = compare(RUN if old is None else old, new)
        self.assertEqual((code, lines[:-1]), (1, list(expected)))

    def test_identical_runs_do_not_differ(self):
        self.assertEqual(compare(RUN, RUN), (0, ["No differences."], ""))

    def test_other_times_amounts_and_stand_ins_do_not_differ(self):
        later = [(PLACED[0], PLACED[1].replace("1", "9").replace("0.00", "41.5")),
                 ORDER.replace("7", "8").replace('"E":1', '"E":5'), ACCOUNT.replace('"5"', '"55.5"')]
        self.assertEqual(compare(RUN, later)[0], 0)

    def test_added_and_removed_fields(self):
        self.assert_reports([PLACED, ORDER.replace('"ap"', '"sp"'), ACCOUNT],
                            "ORDER_TRADE_UPDATE: added field o.sp", "ORDER_TRADE_UPDATE: removed field o.ap")

    def test_changed_type(self):
        self.assert_reports([PLACED, ORDER.replace('"E":1', '"E":"1"'), ACCOUNT],
                            "ORDER_TRADE_UPDATE: E changed type from number to string")

    def test_changed_field_order(self):
        self.assert_reports([PLACED, ORDER.replace('"i":7,"ap":"0"', '"ap":"0","i":7'), ACCOUNT],
                            "ORDER_TRADE_UPDATE: the fields of o changed order")

    def test_an_added_field_alone_does_not_change_the_order(self):
        self.assert_reports([PLACED, ORDER.replace('"i":7', '"new":1,"i":7'), ACCOUNT],
                            "ORDER_TRADE_UPDATE: added field o.new")

    def test_added_and_removed_events(self):
        self.assert_reports([*RUN, ORDER], "added event ORDER_TRADE_UPDATE #2")
        self.assert_reports([ORDER, ACCOUNT], "removed event POST algoOrder")

    def test_reordered_events(self):
        self.assert_reports([PLACED, ACCOUNT, ORDER],
                            "events changed order from ORDER_TRADE_UPDATE, ACCOUNT_UPDATE "
                            "to ACCOUNT_UPDATE, ORDER_TRADE_UPDATE")

    def test_a_reply_and_an_event_have_no_common_order(self):
        self.assertEqual(compare(RUN, [ORDER, PLACED, ACCOUNT])[0], 0)

    def test_new_enumeration_spellings(self):
        self.assert_reports([PLACED, ORDER.replace('"NEW"', '"AMENDMENT"'), ACCOUNT],
                            "ORDER_TRADE_UPDATE: new spelling 'AMENDMENT' in o.x")
        self.assert_reports([(PLACED[0], PLACED[1].replace("NEW", "HELD")), ORDER, ACCOUNT],
                            "POST algoOrder: new spelling 'HELD' in algoStatus")

    def test_a_spelling_seen_earlier_in_the_run_is_not_new(self):
        old = [ORDER, ORDER.replace('"NEW"', '"TRADE"')]
        self.assertEqual(compare(old, [old[1], old[0]])[0], 0)

    def test_listings_are_compared_by_market(self):
        def listing(*rows):
            return json.dumps({"usdm": {"demo": {"endpoint": "unused", "evidence": {"symbols": [
                {"symbol": symbol, "status": status} for symbol, status in rows]}}}})

        old = listing(("AAA", "TRADING"), ("BBB", "SETTLING"))
        self.assertEqual(compare(old, listing(("CCC", "TRADING")))[0], 0)
        self.assert_reports(listing(("AAA", "PAUSED")), "listing usdm demo: new spelling 'PAUSED' in symbols[].status",
                            old=old)

    def test_a_committed_recording_equals_itself_and_can_be_narrowed_to_a_market(self):
        path = Path(comparer.__file__).parents[2] / "tests/fixtures/demo-gte-gtc-2026-12-12.json"
        text = path.read_text(encoding="utf-8")
        whole = json.loads(text)
        self.assertEqual(compare(text, text)[0], 0)
        usdm = json.dumps({"usdm": whole["usdm"]})
        self.assertEqual(compare(text, usdm)[0], 1)
        self.assertEqual(compare(text, usdm, "--only", "usdm")[0], 0)
        self.assertEqual(compare(text, usdm, "--only", "options")[0], 2)

    def test_named_replies_match_the_same_replies_listed_as_events(self):
        named = json.dumps({"usdm": {"algoPlaceResponse": json.loads(PLACED[1])}})
        self.assertEqual(compare(named, [PLACED])[0], 0)

    def test_nothing_comparable_is_an_error_not_agreement(self):
        for broken in ("{", '{"run":"empty"}', recording([]), recording(["not json"])):
            with self.subTest(broken=broken):
                code, lines, message = compare(broken, RUN)
                self.assertEqual((code, lines), (2, []))
                self.assertTrue(message)


if __name__ == "__main__":
    unittest.main()
