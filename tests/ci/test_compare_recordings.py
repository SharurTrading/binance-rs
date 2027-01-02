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
ORDER = '{"e":"ORDER_TRADE_UPDATE","E":1,"o":{"s":"BTCUSDT","x":"NEW","X":"NEW","i":7,"ap":"0"}}'
FILLED = ORDER.replace('"x":"NEW","X":"NEW"', '"x":"TRADE","X":"FILLED"')
ACCOUNT = '{"e":"ACCOUNT_UPDATE","E":2,"a":{"B":[{"a":"USDT","wb":"5"},{"a":"BNB","wb":"6"}],"m":"ORDER"}}'
RUN = [PLACED, ORDER, ACCOUNT]


def recording(events) -> str:
    """A recording whose replies are (name, text) or (name, text, status) and whose events are text."""
    return json.dumps({"run": "made-up", "events": [
        {"raw": event} if isinstance(event, str) else dict(zip(("reply", "raw", "httpStatus"), event))
        for event in events]})


def spot(event: str, subscription=0) -> str:
    """A user event in the envelope that the Spot WebSocket API puts around it."""
    return '{"subscriptionId":%s,"event":%s}' % (subscription, event)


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
                            "ORDER_TRADE_UPDATE NEW/NEW: added field o.sp", "ORDER_TRADE_UPDATE NEW/NEW: removed field o.ap")

    def test_changed_type(self):
        self.assert_reports([PLACED, ORDER.replace('"E":1', '"E":"1"'), ACCOUNT],
                            "ORDER_TRADE_UPDATE NEW/NEW: E changed type from number to string")

    def test_changed_field_order(self):
        self.assert_reports([PLACED, ORDER.replace('"i":7,"ap":"0"', '"ap":"0","i":7'), ACCOUNT],
                            "ORDER_TRADE_UPDATE NEW/NEW: the fields of o changed order")

    def test_an_added_field_alone_does_not_change_the_order(self):
        self.assert_reports([PLACED, ORDER.replace('"i":7', '"new":1,"i":7'), ACCOUNT],
                            "ORDER_TRADE_UPDATE NEW/NEW: added field o.new")

    def test_added_and_removed_events(self):
        self.assert_reports([*RUN, ORDER], "added event ORDER_TRADE_UPDATE NEW/NEW #2")
        self.assert_reports([ORDER, ACCOUNT], "removed event POST algoOrder")

    def test_reordered_events(self):
        self.assert_reports([PLACED, ACCOUNT, ORDER],
                            "events changed order from ORDER_TRADE_UPDATE NEW/NEW, ACCOUNT_UPDATE ORDER "
                            "to ACCOUNT_UPDATE ORDER, ORDER_TRADE_UPDATE NEW/NEW")

    def test_a_reply_and_an_event_have_no_common_order(self):
        self.assertEqual(compare(RUN, [ORDER, PLACED, ACCOUNT])[0], 0)

    def test_the_rows_of_a_list_have_no_order(self):
        swapped = ACCOUNT.replace('{"a":"USDT","wb":"5"},{"a":"BNB","wb":"6"}', '{"a":"BNB","wb":"6"},{"a":"USDT","wb":"5"}')
        self.assertNotEqual(swapped, ACCOUNT)
        self.assertEqual(compare(RUN, [PLACED, ORDER, swapped])[0], 0)

    def test_two_states_of_an_order_in_the_opposite_order(self):
        self.assert_reports([FILLED, ORDER], "events changed order from ORDER_TRADE_UPDATE NEW/NEW, "
                            "ORDER_TRADE_UPDATE TRADE/FILLED to ORDER_TRADE_UPDATE TRADE/FILLED, "
                            "ORDER_TRADE_UPDATE NEW/NEW", old=[ORDER, FILLED])
        for event in ('{"e":"ALGO_UPDATE","o":{"X":"%s"}}', '{"e":"executionReport","x":"NEW","X":"%s"}',
                      '{"e":"ACCOUNT_UPDATE","a":{"m":"%s"}}'):
            old = [event % state for state in ("FIRST", "SECOND", "THIRD")]
            with self.subTest(event=event):
                code, lines, _ = compare(old, [old[0], old[2], old[1]])
                self.assertEqual((code, len(lines)), (1, 2))
                self.assertIn("events changed order", lines[0])

    def test_a_state_that_stops_arriving(self):
        self.assert_reports([ORDER], "removed event ORDER_TRADE_UPDATE TRADE/FILLED", old=[ORDER, FILLED])
        self.assert_reports([ORDER, ORDER], "added event ORDER_TRADE_UPDATE NEW/NEW #2",
                            "removed event ORDER_TRADE_UPDATE TRADE/FILLED", old=[ORDER, FILLED])

    def test_a_renamed_state_does_not_hide_other_changes(self):
        renamed = ORDER.replace('"x":"NEW"', '"x":"AMENDMENT"').replace('"ap"', '"sp"')
        self.assert_reports([PLACED, renamed, ACCOUNT], "added event ORDER_TRADE_UPDATE AMENDMENT/NEW",
                            "removed event ORDER_TRADE_UPDATE NEW/NEW", "ORDER_TRADE_UPDATE: added field o.sp",
                            "ORDER_TRADE_UPDATE: removed field o.ap")

    def assert_reply_change(self, before, after, *expected):
        """Two replies to one call that differ in `expected` only."""
        sides = [[("POST order", *reply)] for reply in (before, after)]
        self.assert_reports(sides[1], *(f"POST order: {one}" for one in expected), old=sides[0])

    def test_changed_values_that_binance_chose(self):
        for before, after, expected in [
            ('{"status":"NEW"}', '{"status":"HELD"}', "status changed from 'NEW' to 'HELD'"),
            ('{"code":-5022}', '{"code":-2021}', "code changed from '-5022' to '-2021'"),
            ('{"code":"200"}', '{"code":"400"}', "code changed from '200' to '400'"),
            ('{"error":{"code":-1}}', '{"error":{"code":-2}}', "error.code changed from '-1' to '-2'"),
            ('{"msg":"success"}', '{"msg":"fail"}', "msg changed from 'success' to 'fail'"),
            ('{"reduceOnly":false}', '{"reduceOnly":true}', "reduceOnly changed from 'false' to 'true'"),
            ('{"actualOrderId":""}', '{"actualOrderId":"123"}',
             "actualOrderId changed type from empty string to string"),
            ('{"quantity":"1"}', '{"quantity":"1.0"}', "quantity writes 1 as 1.0"),
            ('{"price":"0.00"}', '{"price":"0"}', "price writes 0.00 as 0"),
        ]:
            with self.subTest(expected=expected):
                self.assert_reply_change((before,), (after,), expected)

    def test_changed_assets_and_symbols(self):
        fill = '{"e":"ORDER_TRADE_UPDATE","o":{"s":"BTCUSDT","x":"TRADE","X":"FILLED","N":"USDT","ma":"USDT"}}'
        account = ('{"e":"ACCOUNT_UPDATE","a":{"m":"ORDER","B":[{"a":"USDT","wb":"5"}],'
                   '"P":[{"s":"BTCUSDT","ma":"USDT"}]}}')
        reply = ("POST order", '{"symbol":"BTCUSD_PERP","pair":"BTCUSD"}')
        for before, old, new, expected in [
            (fill, '"N":"USDT"', '"N":"BNB"', "ORDER_TRADE_UPDATE TRADE/FILLED: o.N changed from 'USDT' to 'BNB'"),
            (fill, '"ma":"USDT"', '"ma":"BTC"', "ORDER_TRADE_UPDATE TRADE/FILLED: o.ma changed from 'USDT' to 'BTC'"),
            (account, '"ma":"USDT"', '"ma":"BTC"', "ACCOUNT_UPDATE ORDER: a.P[].ma changed from 'USDT' to 'BTC'"),
            (account, '"a":"USDT"', '"a":"BTC"', "ACCOUNT_UPDATE ORDER: a.B[].a changed from 'USDT' to 'BTC'"),
            (account, '"s":"BTCUSDT"', '"s":"BTCUSDC"', "ACCOUNT_UPDATE ORDER: a.P[].s changed from 'BTCUSDT' to 'BTCUSDC'"),
            (reply, "BTCUSD_PERP", "BTCUSD_270326", "POST order: symbol changed from 'BTCUSD_PERP' to 'BTCUSD_270326'"),
            (reply, '"BTCUSD"', '"BTCUSDT"', "POST order: pair changed from 'BTCUSD' to 'BTCUSDT'"),
        ]:
            after = before.replace(old, new) if isinstance(before, str) else (before[0], before[1].replace(old, new))
            with self.subTest(expected=expected):
                self.assert_reports([after], expected, old=[before])

    def test_a_flag_written_as_text(self):
        self.assert_reply_change(('{"reduceOnly":"true"}',), ('{"reduceOnly":"false"}',),
                                 "reduceOnly changed from 'true' to 'false'")

    def test_changed_rate_limits(self):
        def limits(*rows):
            return (json.dumps({"rateLimits": [
                {"rateLimitType": kind, "interval": "MINUTE", "intervalNum": every, "limit": limit, "count": count}
                for kind, every, limit, count in rows]}),)

        weight = ("REQUEST_WEIGHT", 1, 6000, 5)
        before = limits(weight, ("ORDERS", 1, 1200, 4))
        self.assertEqual(compare([("POST order", *before)],
                                 [("POST order", *limits(("ORDERS", 1, 1200, 9), weight))])[0], 0)
        self.assert_reply_change(before, limits(weight, ("ORDERS", 1, 600, 4)),
                                 "limit of rateLimits[] ORDERS MINUTE 1 changed from 1200 to 600")
        self.assert_reply_change(before, limits(weight, ("ORDERS", 5, 1200, 4)),
                                 "added row rateLimits[] ORDERS MINUTE 5", "removed row rateLimits[] ORDERS MINUTE 1")

    def test_funding_information_is_compared_symbol_by_symbol(self):
        def funding(*rows):
            return [("GET fundingInfo", json.dumps([
                {"symbol": symbol, "adjustedFundingRateCap": cap, "fundingIntervalHours": hours}
                for symbol, cap, hours in rows]))]

        old = funding(("AAA", "0.0075", 8), ("BBB", "0.02", 4))
        self.assertEqual(compare(old, funding(("CCC", "0.03", 1), ("AAA", "0.0075", 8)))[0], 0)
        self.assert_reports(funding(("BBB", "0.02", 4), ("AAA", "0.0200", 1)),
                            "GET fundingInfo: [].adjustedFundingRateCap writes 0.02 as 0.0200",
                            "GET fundingInfo: adjustedFundingRateCap of [] AAA changed from 0.0075 to 0.0200",
                            "GET fundingInfo: fundingIntervalHours of [] AAA changed from 8 to 1", old=old)
        self.assert_reports(funding(("AAA", None, 8)),
                            "GET fundingInfo: [].adjustedFundingRateCap changed type from string to null",
                            old=funding(("AAA", "0.0075", 8)))

    def test_changed_http_status(self):
        self.assert_reply_change(("{}", 400), ("{}", 200), "HTTP status changed from 400 to 200")
        self.assertEqual(compare([("POST order", "{}")], [("POST order", "{}", 200)])[0], 0)

    def test_a_field_that_changes_in_only_some_rows(self):
        def rows(*texts):
            return [("GET openAlgoOrders", "[%s]" % ",".join(texts))]

        full, short, swapped = '{"side":"BUY","price":"1"}', '{"side":"BUY"}', '{"price":"1","side":"BUY"}'
        for old, new, expected in [
            ((full, full), (full, short), "field [].price is missing from some rows"),
            ((full, short), (full, full), "field [].price is now in every row"),
            ((full, full), (full, swapped), "the fields of [] changed order"),
            ((full, short), (swapped, short), "the fields of [] changed order"),
        ]:
            with self.subTest(expected=expected):
                self.assert_reports(rows(*new), f"GET openAlgoOrders: {expected}", old=rows(*old))
        self.assertEqual(compare(rows(full, short), rows(short, full, full))[0], 0)

    def test_listings_are_compared_by_market(self):
        def listing(*rows):
            return json.dumps({"usdm": {"demo": {"endpoint": "unused", "evidence": {"symbols": [
                {"symbol": symbol, "status": status} for symbol, status in rows]}}}})

        old = listing(("AAA", "TRADING"), ("BBB", "SETTLING"))
        self.assertEqual(compare(old, listing(("CCC", "TRADING")))[0], 0)
        self.assert_reports(listing(("AAA", "PAUSED")), "listing usdm demo: new value 'PAUSED' in symbols[].status",
                            old=old)

    def test_a_listing_that_names_no_venue_is_from_production(self):
        listing = {"evidence": {"symbols": [{"symbol": "AAA", "status": "TRADING"}]}}
        changed = {"evidence": {"symbols": [{"symbol": "AAA", "status": "PAUSED"}]}}
        old = json.dumps({"usdm": listing})
        self.assertEqual(compare(old, json.dumps({"usdm": {"production": listing}}))[0], 0)
        new = json.dumps({"usdm": {"production": changed, "demo": listing}})
        expected = "symbols[].status changed from 'TRADING' to 'PAUSED'"
        self.assert_reports(new, "added event listing usdm demo", f"listing usdm production: {expected}", old=old)
        self.assertEqual(compare(old, new, "--only", "usdm")[1][:-1],
                         ["added event listing demo", f"listing production: {expected}"])

    def test_a_spot_event_is_compared_inside_its_envelope(self):
        report = ('{"e":"executionReport","E":1,"s":"BTCUSDT","c":"one","x":"NEW","X":"NEW","i":7,"p":"1.0"}')
        ended = report.replace('"X":"NEW"', '"X":"EXPIRED"')
        old = [spot(report), spot(ended)]
        self.assertEqual(compare(old, [spot(report.replace("7", "8"), 1), spot(ended, 1)])[0], 0)
        label = "executionReport NEW/NEW"
        for changed, expected in [
            (spot(report.replace('"c":"one",', "")), "removed field c"),
            (spot(report.replace('"i":7', '"i":"7"')), "i changed type from number to string"),
            (spot(report.replace('"s":"BTCUSDT","c":"one"', '"c":"one","s":"BTCUSDT"')),
             "the fields of the value changed order"),
            (spot(report.replace("BTCUSDT", "BTCUSDC")), "s changed from 'BTCUSDT' to 'BTCUSDC'"),
            (spot(report, '"0"'), "envelope.subscriptionId changed type from number to string"),
            ('{"event":%s,"subscriptionId":0}' % report, "the fields of envelope changed order"),
            ('{"subscriptionId":0,"connection":1,"event":%s}' % report, "added field envelope.connection"),
        ]:
            with self.subTest(expected=expected):
                self.assert_reports([changed, old[1]], f"{label}: {expected}", old=old)
        self.assert_reports([old[1], old[0]], f"events changed order from {label}, executionReport NEW/EXPIRED "
                            f"to executionReport NEW/EXPIRED, {label}", old=old)
        # A list reports its state in fields of its own.
        listed = spot('{"e":"listStatus","l":"EXEC_STARTED","L":"EXECUTING"}')
        done = spot('{"e":"listStatus","l":"ALL_DONE","L":"ALL_DONE"}')
        self.assertIn("events changed order", compare([listed, done], [done, listed])[1][0])

    def test_the_committed_spot_reports_lack_only_the_envelope_of_a_newer_recording(self):
        path = next((Path(comparer.__file__).parents[2] / "tests/fixtures").glob("demo-spot-execution-reports-*.json"))
        text = path.read_text(encoding="utf-8")
        newer = json.loads(text)
        for event in newer["events"]:
            event["raw"] = spot(event["raw"])
        self.assertEqual(compare(text, json.dumps(newer))[:2], (1, [
            *(f"executionReport {state}: added field {field}" for state in ("NEW/PENDING_NEW", "EXPIRED/EXPIRED")
              for field in ("envelope", "envelope.event", "envelope.subscriptionId")), "6 difference(s)."]))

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
