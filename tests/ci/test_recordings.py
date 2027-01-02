# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Offline contracts for scrubbing recordings and for refusing unscrubbed ones."""

from contextlib import redirect_stderr, redirect_stdout
from io import BytesIO, StringIO, TextIOWrapper
import json
from pathlib import Path
import random
import re
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from scripts.ci import check_recordings as checker

recordings = checker.recordings
NAME = "usdm-cross-margin-account-update-2027-02-03.json"
# Made-up values with the shape of real ones.
KEY = "aB3dE6gH" * 8
ORDER = "8389765519993908929"
ALIAS = "TmXqRsAuVz"
CLIENT = "web_K7pQ2mXv9"
UUID = "0199c0de-4a5b-7c6d-8e9f-a0b1c2d3e4f5"
WALLET, PROFIT, ENTRY = "18273.64550912", "-3.0718", "63402.7"
# A time on the day in NAME, and identifiers that only look like a time.
NOW = "1801612800001"
ALGO, SHORT_ORDER = "1234567890123456", "1740100001"
RECENT = checker.recordings.FIRST_RECORDING_MS + 1
ACCOUNT_VALUES = (ORDER, ALIAS, CLIENT, UUID, WALLET, PROFIT.lstrip("-"), ENTRY)

FRAMES = [
    '{"e":"ORDER_TRADE_UPDATE","T":' + NOW + ',"E":' + NOW + ',"i":"' + ALIAS + '","o":{"s":"BTCUSDT",'
    '"c":"' + CLIENT + '","S":"BUY","q":"0.001","ap":"' + ENTRY + '","x":"TRADE","X":"FILLED","i":' + ORDER +
    ',"t":0,"n":"0.02536108","N":"USDT","rp":"0","ps":"BOTH","ma":null}}',
    '{"e":"ACCOUNT_UPDATE","T":' + NOW + ',"E":' + NOW + ',"a":{"B":[{"a":"USDT","wb":"' + WALLET +
    '","cw":"' + WALLET + '","bc":"0"}],"P":[{"s":"BTCUSDT","pa":"0.001","ep":"' + ENTRY + '","cr":"' + PROFIT +
    '","iw":"0.00"}],"m":"ORDER"}}',
    '{"e":"ALGO_UPDATE","T":' + NOW + ',"E":' + NOW + ',"o":{"caid":"' + UUID + '","aid":7,"ai":"' + ORDER + '"}}',
]


def recording(frames=None, **fields) -> str:
    """An account recording, unscrubbed unless its frames are."""
    frames = FRAMES if frames is None else frames
    return json.dumps({
        "run": "made-up", "credentialed": True, "endpoint": "https://demo-fapi.binance.com",
        "scrub": checker.STAND_INS, **fields, "events": [{"raw": frame} for frame in frames],
    }, indent=2) + "\n"


def problems(text, name=NAME) -> list:
    return list(checker.fixture_problems(name, text if isinstance(text, bytes) else text.encode()))


def scrub(text, name=NAME):
    """What a recorder gets back: the exit code, the text to write, and the messages."""
    out, err = TextIOWrapper(BytesIO(), encoding="utf-8"), StringIO()
    with patch("sys.stdin", TextIOWrapper(BytesIO(text.encode()))), redirect_stdout(out), redirect_stderr(err):
        code = checker.main(["--scrub", name])
    out.flush()
    return code, out.buffer.getvalue().decode(), err.getvalue()


class ScrubTests(unittest.TestCase):
    def setUp(self):
        code, self.text, messages = scrub(recording())
        self.assertEqual((code, messages), (0, ""))
        self.frames = [event["raw"] for event in json.loads(self.text)["events"]]

    def test_no_account_value_survives_and_the_result_passes_the_check(self):
        for value in ACCOUNT_VALUES:
            self.assertNotIn(value, self.text)
        self.assertEqual(problems(self.text), [])
        self.assertNotEqual(problems(recording()), [])

    def test_scrubbing_again_changes_nothing(self):
        self.assertEqual(scrub(self.text), (0, self.text, ""))

    def test_everything_but_the_values_stays_as_binance_wrote_it(self):
        def skeleton(frame):
            return re.sub(r"[1-9]", "9", re.sub(r'"(?:c|i|caid)":"[^"]*"', "", frame))

        for before, after in zip(FRAMES, self.frames, strict=True):
            self.assertEqual(re.findall(r'"\w+":', before), re.findall(r'"\w+":', after))
            self.assertEqual(len(before), len(after))
            self.assertEqual(re.sub(r"\d", "0", skeleton(before)), re.sub(r"\d", "0", skeleton(after)))

    def test_one_real_value_has_one_stand_in_across_events_and_json_types(self):
        order, account, algo = (json.loads(frame) for frame in self.frames)
        self.assertEqual(str(order["o"]["i"]), algo["o"]["ai"])
        self.assertEqual(order["o"]["ap"], account["a"]["P"][0]["ep"])
        self.assertEqual(account["a"]["B"][0]["wb"], account["a"]["B"][0]["cw"])
        self.assertIsInstance(order["o"]["i"], int)

    def test_sign_zero_null_and_public_facts_are_kept(self):
        order, account, _ = (json.loads(frame) for frame in self.frames)
        position = account["a"]["P"][0]
        self.assertTrue(position["cr"].startswith("-"))
        self.assertEqual((position["iw"], account["a"]["B"][0]["bc"], order["o"]["rp"]), ("0.00", "0", "0"))
        self.assertEqual((order["o"]["t"], order["o"]["ma"]), (0, None))
        self.assertEqual((order["o"]["s"], order["o"]["x"], order["E"]), ("BTCUSDT", "TRADE", int(NOW)))

    def test_a_listen_key_becomes_the_placeholder(self):
        code, text, _ = scrub(recording([json.dumps({"e": "listenKeyExpired", "E": "1", "listenKey": KEY})]))
        self.assertEqual(code, 0)
        self.assertNotIn(KEY, text)
        self.assertIn("synthetic-listen-key", text)

    def test_what_cannot_be_scrubbed_is_not_written_and_not_quoted(self):
        for frame in [
            '{"e":"ACCOUNT_UPDATE","brandNew":"%s"}' % ORDER,
            '{"e":"BRAND_NEW","i":"%s"}' % ALIAS,
            '{"e":"ACCOUNT_UPDATE","a":{"P":[{"ep":"%s' % ENTRY,
            '{"e":"ACCOUNT_UPDATE","a":{"P":[{"ep":"%sE4"}]}}' % ENTRY,
            '{"e":"ACCOUNT_UPDATE","i":{"uid":%s}}' % ORDER,
        ]:
            with self.subTest(frame=frame[:30]):
                code, text, messages = scrub(recording([frame]))
                self.assertEqual((code, text), (1, ""))
                self.assertIn(NAME, messages)
                for value in ACCOUNT_VALUES:
                    self.assertNotIn(value, messages)

    def test_a_replaced_value_repeated_in_a_public_field_stops_the_recording(self):
        placed = {"algoId": int(ALGO), "clientAlgoId": "echo/algo", "orderId": int(SHORT_ORDER), "avgPrice": ENTRY}
        for value, field in ((ALGO, "msg"), ("echo/algo", "msg"), (SHORT_ORDER, "msg"), (ENTRY, "msg"),
                             (SHORT_ORDER, "updateTime")):
            quoted = f"order {value} does not exist" if field == "msg" else int(value)
            for frames in ([placed, {field: quoted}], [{field: quoted}, placed]):
                with self.subTest(value=value, field=field):
                    code, text, messages = scrub(recording([json.dumps(frame) for frame in frames]))
                    self.assertEqual((code, text), (1, ""))
                    self.assertIn(f".raw.{field} repeats a value", messages)
                    self.assertNotIn(value, messages)
        # A message may hold the value and nothing else.
        for value in (ENTRY, "-" + ENTRY, SHORT_ORDER):
            for frames in ([placed, {"msg": value}], [{"msg": value}, placed]):
                with self.subTest(message=value):
                    code, text, messages = scrub(recording([json.dumps(frame) for frame in frames]))
                    self.assertEqual((code, text), (1, ""))
                    self.assertNotIn(value, messages)
        # The price an order asked for is public, also when it is the price it got.
        self.assertEqual(scrub(recording([json.dumps({"avgPrice": ENTRY, "price": ENTRY})]))[0], 0)

    def test_a_credential_in_a_public_field_is_not_written_and_not_quoted(self):
        secrets = {
            "a mixed key": KEY, "a signature": "0a1b2c3d" * 8, "a key with few digits": "aBcDeFgH" * 8,
            "a stream address": "wss://demo-fstream.binance.com/ws/" + "aBcDeFgH" * 3,
            "an email address": "someone@" + "mail.binance.com",
            "a signed query": "timestamp=1&signature" + "=" + "0a1b2c3d" * 8,
        }
        for kind, secret in secrets.items():
            for text in (recording([json.dumps({"msg": secret})]), recording([], note=secret),
                         recording([json.dumps({"symbol": secret.upper()})])):
                with self.subTest(kind=kind):
                    code, written, messages = scrub(text)
                    self.assertEqual((code, written), (1, ""))
                    self.assertIn(NAME, messages)
                    self.assertNotIn(secret, messages)
                    self.assertNotIn(secret.upper(), messages)

    def test_the_credential_check_runs_on_what_the_scrubber_lets_through(self):
        # Nothing else objects to an address in a note, so only the credential check can.
        for secret, rule in (("someone@" + "mail.binance.com", "an email address"), ("8.8." + "4.4", "an IP address"),
                             ("-----BEGIN " + "EC PRIVATE KEY-----", "a private key")):
            code, text, messages = scrub(recording([], note=secret))
            self.assertEqual((code, text), (1, ""))
            self.assertIn(rule, messages)
            self.assertNotIn(secret, messages)

    def test_unreadable_input_is_not_quoted(self):
        code, text, messages = scrub('{"orderId": %s' % ORDER)
        self.assertEqual((code, text), (1, ""))
        self.assertNotIn(ORDER, messages)


class StandInTests(unittest.TestCase):
    def test_amounts_keep_sign_width_point_and_outer_zeros_and_stay_distinct(self):
        generator, stand_ins, seen = random.Random(265), recordings.StandIns(), {}
        for _ in range(2000):
            whole, places = generator.randrange(10 ** generator.randrange(1, 7)), generator.randrange(0, 12)
            text = generator.choice(["", "-"]) + str(whole)
            if places:
                text += "." + "".join(generator.choices("0000123456789", k=places))
            result = stand_ins.amount(text)
            self.assertEqual(re.sub(r"\d", "0", result), re.sub(r"\d", "0", text))
            self.assertEqual(result.lstrip("-0.")[:1] == "", text.lstrip("-0.")[:1] == "")
            outer = re.compile(r"^[-0.]*|[0.]*$")
            self.assertEqual(outer.findall(result), outer.findall(text))
            self.assertEqual(seen.setdefault(result.lstrip("-"), text.lstrip("-")), text.lstrip("-"))

    def test_the_same_amount_written_twice_has_one_stand_in(self):
        stand_ins = recordings.StandIns()
        self.assertEqual(float(stand_ins.amount("41.75")), float(stand_ins.amount("41.7500")))
        self.assertEqual(stand_ins.amount("-41.75"), "-" + stand_ins.amount("41.75"))

    def test_identifiers_keep_their_length_and_absence(self):
        stand_ins = recordings.StandIns()
        for text in (ORDER, CLIENT, UUID, ALIAS, "42", "7"):
            result = stand_ins.identifier(text)
            self.assertEqual((len(result), result.isdigit()), (len(text), text.isdigit()))
            self.assertEqual(stand_ins.identifier(text), result)
        self.assertEqual([stand_ins.identifier(text) for text in ("", "0", "-1")], ["", "0", "-1"])

    def test_a_spot_event_is_scrubbed_inside_its_envelope(self):
        name = "demo-spot-execution-reports-2027-02-03.json"
        report = ('{"subscriptionId":0,"event":{"e":"executionReport","E":%s,"s":"BTCUSDT","c":"%s","S":"SELL",'
                  '"q":"0.00014000","X":"FILLED","i":%s,"L":"%s","n":"0.02536108","N":"USDT","W":%s}}'
                  % (NOW, UUID, ORDER, ENTRY, NOW))
        raw = recording([report], endpoint="wss://demo-ws-api.binance.com/ws-api/v3")
        code, text, messages = scrub(raw, name)
        self.assertEqual((code, messages), (0, ""))
        for value in ACCOUNT_VALUES:
            self.assertNotIn(value, text)
        frame = json.loads(json.loads(text)["events"][0]["raw"])
        self.assertEqual(list(frame), ["subscriptionId", "event"])
        self.assertEqual((frame["subscriptionId"], frame["event"]["q"]), (0, "0.00014000"))
        self.assertEqual(problems(text, name), [])
        self.assertIn("$.events[0].raw.event.i is not a stand-in", problems(raw, name))
        # What is new, in the envelope or in the event, is still refused.
        for old, new, place in (('"subscriptionId":0', '"subscriptionId":0,"zz":1', "zz"), ('"S":', '"zz":', "event.zz")):
            code, text, messages = scrub(raw.replace(json.dumps(old)[1:-1], json.dumps(new)[1:-1]), name)
            self.assertEqual((code, text), (1, ""))
            self.assertIn(f"$.events[0].raw.{place} is not classified", messages)

    def test_every_documented_field_of_a_spot_user_event_is_classified(self):
        shapes = json.loads((checker.ROOT / "tests/fixtures/stream-shapes.json").read_text(encoding="utf-8"))
        kinds = {"outboundAccountPosition", "balanceUpdate", "executionReport", "listStatus",
                 "eventStreamTerminated", "externalLockUpdate"}
        events = [case["response"] for case in shapes["cases"] if case["product"] == "spot"
                  and case["operation"] in kinds and "future_evidence" not in case["variant"]]
        self.assertEqual({event["e"] for event in events}, kinds)
        for event in [*events, {"e": "serverShutdown", "E": 1, "T": 1}]:
            with self.subTest(event=event["e"]):
                found = problems(recording([json.dumps({"subscriptionId": 0, "event": event})]))
                self.assertEqual([one for one in found if "classified" in one or "look like" in one], [])

    def test_every_documented_field_of_a_spot_order_list_reply_is_classified(self):
        shapes = json.loads((checker.ROOT / "tests/fixtures/response-shapes.json").read_text(encoding="utf-8"))
        replies = [case["response"] for case in shapes["cases"] if case["product"] == "spot"
                   and case["operation"] in ("orderListPlaceOpoco", "userDataStreamSubscribeSignature")]
        fields = {name for reply in replies for report in reply.get("orderReports", []) for name in report}
        self.assertLessEqual({"peggedPrice", "expiryReason", "cummulativeQuoteQty"}, fields)
        for reply in replies:
            found = problems(recording([json.dumps({"id": "id01", "status": 200, "result": reply})]))
            self.assertEqual([one for one in found if "classified" in one or "look like" in one], [])

    def test_every_documented_field_of_an_algo_order_reply_is_classified(self):
        shapes = json.loads((checker.ROOT / "tests/fixtures/response-shapes.json").read_text(encoding="utf-8"))
        names = ("newAlgoOrder", "queryAlgoOrder", "openAlgoOrders", "currentAllAlgoOpenOrders", "cancelAlgoOrder")
        cases = [case for case in shapes["cases"] if case["product"] in ("coinm", "usdm") and case["operation"] in names]
        self.assertIn(("coinm", "openAlgoOrders"), {(case["product"], case["operation"]) for case in cases})
        for case in cases:
            found = problems(recording([json.dumps(case["response"])]))
            self.assertEqual([one for one in found if "not classified" in one], [], case["operation"])

    def test_every_account_value_of_a_reply_is_replaced(self):
        # Named here and not read from recording_fields.json, so that a field moved to another class fails.
        values = {
            "id": "probe-7Kq2", "orderId": 8389765519, "clientOrderId": "web_K7pQ2mXv9", "modifyId": 4420917,
            "algoId": 1234567890123, "clientAlgoId": "algo_Zt81xYw", "actualOrderId": "8389765523",
            "orderListId": 730912, "listClientOrderId": "list_Qm4v7Rb", "preventedMatchId": 90517, "strategyId": 48213,
            "avgPrice": "63402.7", "actualPrice": "63417.2", "cumQuote": "18273.64", "cumBase": "0.02881734",
            "cummulativeQuoteQty": "5.98127361", "preventedQuantity": "0.00417", "peggedPrice": "49377.81",
        }
        code, text, messages = scrub(recording([json.dumps({"id": 1, "result": {"orderReports": [values]}})]))
        self.assertEqual((code, messages), (0, ""))
        written = json.loads(json.loads(text)["events"][0]["raw"])["result"]["orderReports"][0]
        self.assertEqual(list(written), list(values))
        for name, value in values.items():
            self.assertIs(type(written[name]), type(value), name)
            self.assertNotIn(str(value), text, name)

    def test_what_an_order_list_spent_is_scrubbed_and_what_it_asked_for_is_not(self):
        report = {"orderId": int(ORDER), "price": "49500.00000000", "cummulativeQuoteQty": WALLET}
        code, text, messages = scrub(recording([json.dumps({"id": 1, "result": {"orderReports": [report]}})]))
        self.assertEqual((code, messages), (0, ""))
        written = json.loads(json.loads(text)["events"][0]["raw"])["result"]["orderReports"][0]
        self.assertEqual(written["price"], report["price"])
        self.assertNotIn(WALLET, text)
        # The price of a fill would stand in a field of the same name as the price asked for, so
        # a reply that lists its fills is refused.
        report["fills"] = [{"price": ENTRY}]
        code, text, messages = scrub(recording([json.dumps({"id": 1, "result": {"orderReports": [report]}})]))
        self.assertEqual((code, text), (1, ""))
        self.assertIn("orderReports[0].fills is not classified", messages)

    def test_running_out_of_stand_ins_is_an_error_not_a_repeat(self):
        for kind, values in (("identifier", "123456789"), ("amount", "123456789")):
            stand_ins = recordings.StandIns()
            give = getattr(stand_ins, kind)
            self.assertEqual(len({give(value) for value in values}), 9)
        with self.assertRaises(ValueError):
            stand_ins = recordings.StandIns()
            for number in range(200):
                stand_ins.identifier(f"{number + 100}"[-1:] + "x")


class CheckTests(unittest.TestCase):
    def test_this_repository_passes(self):
        self.assertEqual(checker.check(checker.ROOT), [])

    def test_every_field_of_a_recording_must_be_classified(self):
        for frame, place in [
            ('{"e":"ACCOUNT_UPDATE","a":{"P":[{"s":"BTCUSDT","zz":"1"}]}}', "$.events[0].raw.a.P[0].zz"),
            ('{"orderId":1,"zz":null}', "$.events[0].raw.zz"),
            ('{"e":"SOMETHING_NEW"}', "$.events[0].raw is an event of a kind"),
        ]:
            with self.subTest(place=place):
                self.assertTrue(any(place in found for found in problems(recording([frame]))))

    def test_a_field_is_read_by_the_event_that_carries_it(self):
        # `i` is the account alias of one event and the order of another; `s` is never either.
        self.assertEqual(problems(recording(['{"e":"ACCOUNT_UPDATE","i":"id01"}'])), [])
        self.assertIn("$.events[0].raw.s is not classified in recording_fields.json",
                      problems(recording(['{"e":"ACCOUNT_UPDATE","s":"BTCUSDT"}'])))

    def test_a_real_value_is_named_by_place_and_never_shown(self):
        found = "\n".join(problems(recording()))
        self.assertIn("$.events[1].raw.a.B[0].wb is not a stand-in", found)
        for value in ACCOUNT_VALUES:
            self.assertNotIn(value, found)

    def test_an_identifier_used_as_a_field_name_is_not_shown(self):
        found = "\n".join(problems(recording(['{"%s":1}' % ORDER])))
        self.assertIn("(unprintable member)", found)
        self.assertNotIn(ORDER, found)

    def test_an_identifier_in_a_public_field_is_refused(self):
        self.assertTrue(problems(recording([], note=f"order {ORDER} filled")))
        self.assertEqual(problems(recording([], note=f"order filled at {NOW}")), [])

    def test_only_a_time_near_the_recording_is_taken_for_one(self):
        for digits in (ALGO, SHORT_ORDER, "1" + ORDER[:12], "1700000000001"):
            with self.subTest(digits=digits):
                self.assertTrue(problems(recording([], note=f"order {digits}")))
                self.assertTrue(problems(recording(['{"updateTime":%s}' % digits])))
        for digits in (NOW, NOW[:10], NOW + "000"):
            self.assertEqual(problems(recording(['{"updateTime":%s}' % digits])), [])

    def test_a_value_sits_only_where_its_kind_belongs(self):
        nested = json.dumps({"orderId": ORDER[:8]})
        for frame, place in [
            ({"side": CLIENT}, "side"), ({"type": UUID}, "type"), ({"symbol": CLIENT}, "symbol"),
            ({"price": ALIAS}, "price"), ({"msg": f"rejected {CLIENT}"}, "msg"),
            ({"msg": f"got {nested}"}, "msg"), ({"msg": nested}, "msg"), ({"result": [ALIAS]}, "result[0]"),
            ({"result": [[48213]]}, "result[0][0]"), ({"orderId": {"a": 1}}, "orderId"),
        ]:
            with self.subTest(place=place):
                found = problems(recording([json.dumps(frame)]))
                self.assertTrue(any(one.startswith(f"$.events[0].raw.{place} ") for one in found), found)
                self.assertNotIn(ALIAS, "".join(found))
        self.assertTrue(problems(recording([json.dumps([CLIENT, 48213])])))
        self.assertTrue(problems(json.dumps({**json.loads(recording([])), "events": [ALIAS]})))
        for frame in ({"side": "BUY"}, {"status": 200}, {"priceMatch": "OPPONENT_5"}, {"reduceOnly": "true"},
                      {"symbol": "BTCUSD_270326"}, {"symbol": "\u5e01\u5b89USDT"}, {"side": ""},
                      {"contractType": "CURRENT_QUARTER DELIVERING"}, {"price": "-0.5"}, {"error": {"msg": "no."}}):
            with self.subTest(frame=frame):
                self.assertEqual(problems(recording([json.dumps(frame)])), [])

    def test_a_repeated_field_cannot_hide_a_value(self):
        text = recording(['{"orderId":1,"orderId":2}'])
        self.assertIn("$.events[0].raw.orderId is repeated", problems(text))

    def test_files_must_be_declared_readable_json(self):
        good = recording([])
        self.assertEqual(problems(good), [])
        for name in ("new.json", "usdm-cross-margin-account-update.json",
                     NAME.replace("02-03", "02-30"), "sub/" + NAME, NAME + ".bak"):
            with self.subTest(name=name):
                self.assertTrue(any("not declared" in found for found in problems(good, name)))
        self.assertTrue(problems(b"\xff\xfe"))
        self.assertTrue(problems(good + "{}"))
        self.assertTrue(problems("[NaN]"))

    def test_an_account_recording_names_demo_and_never_production(self):
        self.assertTrue(problems(recording([], endpoint="https://fapi.binance.com")))
        self.assertTrue(problems(recording([], endpoint="unstated")))
        self.assertTrue(problems(recording([], rest="wss://fstream.binance.com")))
        self.assertTrue(problems(recording([], credentialed=False)))
        self.assertEqual(problems(recording([], endpoint="wss://testnet.binancefuture.com")), [])

    def test_an_account_recording_says_that_its_values_are_stand_ins(self):
        for scrub_note in ("", "Nothing was replaced.", None):
            self.assertTrue(any(one.startswith("$.scrub ") for one in problems(recording([], scrub=scrub_note))))
        unsaid = json.loads(recording([]))
        del unsaid["scrub"]
        self.assertTrue(any(one.startswith("$.scrub ") for one in problems(json.dumps(unsaid))))

    def test_a_recording_is_an_object_or_a_list(self):
        for text in ("null", "7", json.dumps(ALIAS)):
            found = problems(text)
            self.assertIn("$ is not a JSON object or list", found)
            self.assertNotIn(ALIAS, "".join(found))

    def test_a_public_recording_holds_no_account_field(self):
        name = "exchange-info-2027-02-03.json"
        listing = {"credentialed": False, "usdm": {"evidence": {"symbols": [{"symbol": "BTCUSDT"}]}}}
        self.assertEqual(problems(json.dumps(listing), name), [])
        listing["usdm"]["evidence"]["symbols"][0]["orderId"] = 0
        self.assertIn("account data", "".join(problems(json.dumps(listing), name)))
        self.assertTrue(problems(json.dumps({"credentialed": True}), name))

    def test_credentials_are_refused_in_every_kind_of_file_and_in_text(self):
        secrets = {
            "api key": KEY,
            "lower-case listen key": "a1b2x3y4" * 8,
            "stream address": "wss://demo-fstream.binance.com/ws/" + KEY[:30],
            "private key": "-----BEGIN " + "EC PRIVATE KEY-----",
            "authorization header": "Authorization: " + "Bearer abcdef",
            "key header": "X-MBX-APIKEY" + ": abcdef123",
            "signed query": "timestamp=1&signature" + "=" + "0a1b2c3d" * 8,
            "email": "someone@" + "mail.binance.com",
            "ip": "8.8." + "4.4",
            "ip v6": ":".join(["2606", "4700", "4700", "", "1111"]),
        }
        for kind, secret in secrets.items():
            escaped = "".join(f"\\u{ord(character):04x}" for character in secret)
            inner = json.dumps({"msg": secret})
            for text in (
                json.dumps({"note": secret}),
                json.dumps({secret: 1}),
                '{"note": "%s"}' % escaped,
                json.dumps({"raw": inner}),
                json.dumps({"raw": json.dumps({"raw": inner})}),
                secret,
            ):
                for name in ("stream-shapes.json", NAME, "exchange-info-2027-02-03.json", "notes.txt"):
                    with self.subTest(kind=kind, name=name, text=text[:12]):
                        found = [one for one in problems(text, name) if recordings_rule(one)]
                        self.assertTrue(found)
                        self.assertNotIn(secret, "".join(found))

    def test_a_credential_field_holds_only_a_placeholder(self):
        for field in ("listenKey", "apiKey", "api_key", "signature", "secretKey", "X-MBX-APIKEY", "authorization"):
            with self.subTest(field=field):
                self.assertTrue(problems(json.dumps({field: "abc1"}), "stream-shapes.json"))
                self.assertEqual(problems(json.dumps({field: "<" + "value>"}), "stream-shapes.json"), [])

    def test_a_recording_holds_no_long_run_of_letters_and_digits(self):
        for run in ("0a1b2c3d" * 8, "aBcDeFgH" * 8, "ABCDEFGH" * 6):
            for name in (NAME, "exchange-info-2027-02-03.json"):
                with self.subTest(run=run[:8], name=name):
                    self.assertTrue(any("as long as a key" in one for one in problems(json.dumps({"note": run}), name)))
            self.assertEqual(problems(json.dumps({"note": run}), "stream-shapes.json"), [])

    def test_a_credential_is_found_when_its_name_and_value_are_on_two_lines(self):
        for text in ('let signature =\n    "%s";' % ("0a1b2c3d" * 8), '"X-MBX-APIKEY":\n  "%s"' % KEY[:20],
                     '"listenKey":\n  "%s"' % KEY[:20]):
            with self.subTest(text=text[:12]):
                found = list(checker.text_problems("first line\n" + text))
                self.assertTrue(found)
                self.assertTrue(all(one.startswith("line 2: ") for one in found))

    def test_hashes_documentation_addresses_and_loopback_are_not_credentials(self):
        text = f"{'0a1b2c3d' * 8} 0x{'aB12' * 10} 127.0.0.1 192.0.2.17 [::1] sub@test.com tool@0.23.3 1.2.3"
        self.assertEqual(recordings.credentials(text), [])

    def test_a_recorded_event_in_a_synthetic_file_follows_the_recording_rules(self):
        event = {"e": "ORDER_TRADE_UPDATE", "E": RECENT, "o": {"i": int(ORDER)}}
        self.assertEqual(problems(json.dumps({"cases": [event]}), "stream-shapes.json"),
                         ["$.cases[0].o.i is not a stand-in"])
        event["E"] = 1_700_000_000_000
        self.assertEqual(problems(json.dumps({"cases": [event]}), "stream-shapes.json"), [])

    def test_a_recorded_event_held_as_text_in_a_synthetic_file_follows_them_too(self):
        def frame(time):
            return json.dumps({"e": "ACCOUNT_UPDATE", "E": time, "i": ALIAS, "a": {"B": [{"a": "USDT", "wb": WALLET}]}})

        raw, old = frame(RECENT), frame(1_700_000_000_000)
        for name in ("stream-shapes.json", "response-shapes.json"):
            for held in (raw, json.dumps({"data": raw})):
                with self.subTest(name=name, held=held[:9]):
                    inner = "" if held is raw else ".data"
                    self.assertEqual(problems(json.dumps({"cases": [{"raw": held}]}), name),
                                     [f"$.cases[0].raw{inner}.i is not a stand-in",
                                      f"$.cases[0].raw{inner}.a.B[0].wb is not a stand-in"])
            # An account recording saved under the wrong name.
            self.assertTrue(problems(recording([raw]), name))
            for held in ("got " + raw, raw + "\n" + raw):
                found = problems(json.dumps({"cases": [{"note": held}]}), name)
                self.assertEqual([one.split(" ")[0] for one in found], ["$.cases[0].note"])
                self.assertNotIn(WALLET, "".join(found))
            self.assertEqual(problems(json.dumps({"cases": [{"raw": old}, {"raw": "got " + old}]}), name), [])

    def test_a_case_that_says_it_is_recorded_holds_a_checked_reply(self):
        def found(**case):
            return problems(json.dumps([{"provenance": "recorded-demo-probe", **case}]), "stream-shapes.json")

        reply = json.dumps({"orderId": int(ORDER)})
        self.assertEqual(found(response=reply), ["$[0].response.orderId is not a stand-in"])
        self.assertEqual(found(response=json.dumps({"orderId": 1000000000000000001})), [])
        for response in (f"order {ORDER}", None, 7, True):
            with self.subTest(response=response):
                self.assertEqual(found(response=response), ["$[0].response is not a JSON object or list"])
        # What lies beside the reply is checked as well.
        beside = {"updateTime": RECENT, "orderId": int(ORDER)}
        self.assertEqual(found(response={}, sent=beside), ["$[0].sent.orderId is not a stand-in"])

    def test_a_recorded_reply_in_a_synthetic_file_follows_them_too_but_a_documented_one_does_not(self):
        source = "https://developers.binance.com/en/docs/example"
        documented = int(next(iter(recordings.RULES["documentedTimes"])))

        def found(**case):
            return problems(json.dumps({"cases": [{"source": source, **case}]}), "response-shapes.json")

        refused = ["$.cases[0].response.orderId is not a stand-in"]
        for name in ("updateTime", "time", "timestamp", "createdAt"):
            reply = {"orderId": int(ORDER), name: RECENT}
            self.assertIn(refused[0], found(response=reply))
        self.assertEqual(found(provenance="recorded-demo-rest-probe", response={"orderId": int(ORDER)}), refused)
        self.assertTrue(found(provenance="recorded-demo-rest-probe", reply={"orderId": int(ORDER)}))
        self.assertEqual(found(response={"orderId": int(ORDER), "updateTime": documented}), [])
        self.assertEqual(found(response={"orderId": int(ORDER), "updateTime": 1_700_000_000_000}), [])

    def test_recordings_and_credentials_quoted_outside_the_fixtures_are_refused(self):
        young = str(RECENT)
        quoted = {
            "tests/quoted.rs": 'json!({"e":"ALGO_UPDATE","E":%s_i64})' % f"{int(young):_}",
            "tests/raw.rs": '"{\\"E\\":%s}"' % young,
            "docs/quoted.md": '{"updateTime": %s}' % young,
            "docs/broken.md": '{"timestamp":\n  %s}' % young,
            "README.md": '{"E": "%s"}' % young,
            "src/lib.rs": "// " + KEY,
            "schema/facts.json": '{"listenKey": "%s"}' % KEY[:20],
            **{name: "X-MBX-APIKEY" + ": abcdef123" for name in
               (".github/workflows/ci.yml", "hooks/pre-commit", "Cargo.toml", "notes.txt", "benches/b.rs")},
        }
        passing = {"tests/old.rs": 'json!({"E":1_700_000_000_000_i64})', "schema/times.json": '{"E": %s}' % young,
                   ".gitignore": ".env\n", ".env": KEY}
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            subprocess.run(["git", "init", "--quiet", folder], check=True)
            for name, text in {**quoted, **passing}.items():
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text(text)
            subprocess.run(["git", "-C", folder, "add", "Cargo.toml"], check=True)
            (root / "tests/fixtures").mkdir()
            (root / "tests/fixtures/extra.bin").write_bytes(b"\x00")
            found = checker.check(root)
        self.assertEqual({one.split(":")[0] for one in found}, {*quoted, "tests/fixtures/extra.bin"})
        self.assertNotIn(young, "".join(found))

    def test_a_folder_that_git_cannot_list_is_an_error_not_a_pass(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict("os.environ", GIT_CEILING_DIRECTORIES=folder):
            with self.assertRaises(subprocess.CalledProcessError):
                checker.check(Path(folder))


def recordings_rule(problem: str) -> bool:
    """Whether a problem is about a credential, not about the made-up file around it."""
    rules = (*recordings.CREDENTIALS, "an email address", "an IP address", "a credential field",
             "text as long as a key")
    return any(rule in problem for rule in rules)


if __name__ == "__main__":
    unittest.main()
