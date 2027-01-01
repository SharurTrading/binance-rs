# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Offline contracts for scrubbing recordings and for refusing unscrubbed ones."""

from contextlib import redirect_stderr, redirect_stdout
from io import BytesIO, StringIO, TextIOWrapper
import json
from pathlib import Path
import random
import re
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
ACCOUNT_VALUES = (ORDER, ALIAS, CLIENT, UUID, WALLET, PROFIT.lstrip("-"), ENTRY)

FRAMES = [
    '{"e":"ORDER_TRADE_UPDATE","T":1700000000001,"E":1700000000002,"i":"' + ALIAS + '","o":{"s":"BTCUSDT",'
    '"c":"' + CLIENT + '","S":"BUY","q":"0.001","ap":"' + ENTRY + '","x":"TRADE","X":"FILLED","i":' + ORDER +
    ',"t":0,"n":"0.02536108","N":"USDT","rp":"0","ps":"BOTH","ma":null}}',
    '{"e":"ACCOUNT_UPDATE","T":1700000000001,"E":1700000000002,"a":{"B":[{"a":"USDT","wb":"' + WALLET +
    '","cw":"' + WALLET + '","bc":"0"}],"P":[{"s":"BTCUSDT","pa":"0.001","ep":"' + ENTRY + '","cr":"' + PROFIT +
    '","iw":"0.00"}],"m":"ORDER"}}',
    '{"e":"ALGO_UPDATE","T":1700000000003,"E":1700000000004,"o":{"caid":"' + UUID + '","aid":7,"ai":"' + ORDER + '"}}',
]


def recording(frames=None, **fields) -> str:
    """An account recording, unscrubbed unless its frames are."""
    frames = FRAMES if frames is None else frames
    return json.dumps({
        "run": "made-up", "credentialed": True, "endpoint": "https://demo-fapi.binance.com",
        **fields, "events": [{"raw": frame} for frame in frames],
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
        self.assertEqual((order["o"]["s"], order["o"]["x"], order["E"]), ("BTCUSDT", "TRADE", 1700000000002))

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
        self.assertEqual(problems(recording([], note="order filled at 1700000000001")), [])

    def test_a_repeated_field_cannot_hide_a_value(self):
        text = recording(['{"orderId":1,"orderId":2}'])
        self.assertIn("$.events[0].raw.orderId is repeated", problems(text))

    def test_files_must_be_declared_readable_json(self):
        good = recording([])
        self.assertEqual(problems(good), [])
        for name in ("new.json", "usdm-cross-margin-account-update.json", "sub/" + NAME, NAME + ".bak"):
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

    def test_hashes_documentation_addresses_and_loopback_are_not_credentials(self):
        text = f"{'0a1b2c3d' * 8} 0x{'aB12' * 10} 127.0.0.1 192.0.2.17 [::1] sub@test.com tool@0.23.3 1.2.3"
        self.assertEqual(recordings.credentials(text), [])

    def test_a_recorded_event_in_a_synthetic_file_follows_the_recording_rules(self):
        event = {"e": "ORDER_TRADE_UPDATE", "E": checker.FIRST_RECORDING_MS, "o": {"i": int(ORDER)}}
        self.assertEqual(problems(json.dumps({"cases": [event]}), "stream-shapes.json"),
                         ["$.cases[0].o.i is not a stand-in"])
        event["E"] = 1_700_000_000_000
        self.assertEqual(problems(json.dumps({"cases": [event]}), "stream-shapes.json"), [])

    def test_a_recorded_reply_in_a_synthetic_file_follows_them_too_but_a_documented_one_does_not(self):
        case = {"response": {"orderId": int(ORDER), "updateTime": checker.FIRST_RECORDING_MS}}
        self.assertEqual(problems(json.dumps({"cases": [case]}), "response-shapes.json"),
                         ["$.cases[0].response.orderId is not a stand-in"])
        case["source"] = "https://developers.binance.com/en/docs/example"
        self.assertEqual(problems(json.dumps({"cases": [case]}), "response-shapes.json"), [])

    def test_recordings_and_credentials_quoted_outside_the_fixtures_are_refused(self):
        young = str(checker.FIRST_RECORDING_MS + 1)
        quoted = {
            "tests/quoted.rs": 'json!({"e":"ALGO_UPDATE","E":%s_i64})' % f"{int(young):_}",
            "tests/raw.rs": '"{\\"E\\":%s}"' % young,
            "docs/quoted.md": '{"updateTime": %s}' % young,
            "README.md": '{"E": "%s"}' % young,
            "src/lib.rs": "// " + KEY,
            "schema/facts.json": '{"listenKey": "%s"}' % KEY[:20],
        }
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for name, text in {**quoted, "tests/old.rs": 'json!({"E":1_700_000_000_000_i64})',
                               "schema/times.json": '{"E": %s}' % young}.items():
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text(text)
            (root / "tests/fixtures").mkdir()
            (root / "tests/fixtures/extra.bin").write_bytes(b"\x00")
            found = checker.check(root)
        self.assertEqual({one.split(":")[0] for one in found}, {*quoted, "tests/fixtures/extra.bin"})
        self.assertNotIn(young, "".join(found))


def recordings_rule(problem: str) -> bool:
    """Whether a problem is about a credential, not about the made-up file around it."""
    rules = (*recordings.CREDENTIALS, "an email address", "an IP address", "a credential field")
    return any(rule in problem for rule in rules)


if __name__ == "__main__":
    unittest.main()
