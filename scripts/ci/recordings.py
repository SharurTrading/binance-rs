# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Replace the account data in a Binance recording with stand-ins, in place.

`recording_fields.json` beside this file says what each field holds. A stand-in depends
only on the shape of the real value and on the order in which distinct values first
appear, so scrubbing a scrubbed recording changes nothing. That is the check: a value
that scrubbing would change is not a stand-in. Problems name a place, never a value.

Every other string must look like what its field holds: a number, an enumeration spelling, a
symbol, or text without anything that could be an identifier.
"""

from dataclasses import dataclass
from datetime import date
import ipaddress
import json
from json.decoder import JSONDecodeError, scanstring
from pathlib import Path
import re

RULES = json.loads(Path(__file__).with_name("recording_fields.json").read_text(encoding="utf-8"))
PUBLIC = ("public", "enumeration", "symbol", "text")
PLACEHOLDER = "synthetic-listen-key"

NUMBER = re.compile(r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?")
PLAIN_DECIMAL = re.compile(r"-?[0-9]+(?:\.[0-9]+)?")
UUID = re.compile(r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}")
# Longer than any quantity or price part: unless it is a time, an identifier gone astray.
LONG_DIGITS = re.compile(r"[0-9]{9,}")
# Binance spells its constants in capitals. `spellings` in recording_fields.json lists the others.
SPELLING = re.compile(r"[A-Z]+(?:[_ ][A-Z]+)*(?:_[0-9]{1,2})?|[0-9]{1,3}")
# An asset or a market, such as 1000SHIBUSDT or BTCUSD_261225. Some are not spelled in ASCII.
SYMBOL = re.compile(r"(?:[A-Z0-9]|[^\x00-\x7f]){1,24}(?:_[A-Z0-9]{1,8})?")
# A word of letters and digits together, such as a client order ID.
MIXED_WORD = re.compile(r"(?=\w*[0-9])(?=\w*[A-Za-z])\w{8,}", re.ASCII)
# Shorter values cannot tell an account from any other, and turn up everywhere by chance.
TELLING = 4
DAY_MS = 86_400_000
# The first recording in this repository is younger than this.
FIRST_RECORDING_MS = 1_790_812_800_000
RECORDING_YEARS = (FIRST_RECORDING_MS, FIRST_RECORDING_MS + 3650 * DAY_MS)
FIELD_NAME = re.compile(r"[A-Za-z_]{1,32}")
# The note that says who authorized a session shares its name with the HTTP header.
PROSE = re.compile(r"(?i)(?!basic |bearer |digest |hmac )[a-z-]+(?: [a-z0-9;:,.-]{1,20}){3,}")
SECRET_NAMES = {
    "listenkey", "listentoken", "apikey", "xmbxapikey", "secretkey", "apisecret", "secret",
    "signature", "token", "passphrase", "password", "privatekey", "authorization",
}


@dataclass(frozen=True)
class Node:
    """One JSON value and where its text lies. `value` keeps numbers as written."""

    kind: str
    start: int
    end: int
    value: object


def times_around(day: str) -> tuple:
    """The times, in milliseconds, that a recording of this day may hold: those of the run
    itself, of orders some weeks older, and of an order's expiry up to a year later."""
    start = (date.fromisoformat(day) - date(1970, 1, 1)).days * DAY_MS
    return start - 31 * DAY_MS, start + 400 * DAY_MS


def is_time(digits: str, window: tuple = RECORDING_YEARS) -> bool:
    """Whether digits are an epoch time, in seconds, milliseconds or microseconds, in `window`."""
    scale = {10: 1000, 13: 1, 16: 0.001}.get(len(digits))
    return scale is not None and digits.isdecimal() and window[0] <= int(digits) * scale <= window[1]


def parse(text: str) -> Node:
    """Read JSON without losing member order, repeated members or the way numbers are written."""
    try:
        node = _value(text, _space(text, 0))
        if _space(text, node.end) != len(text):
            raise JSONDecodeError("text after the value", text, node.end)
    except (IndexError, StopIteration, RecursionError):
        raise JSONDecodeError("unfinished value", text, len(text)) from None
    return node


def _space(text: str, at: int) -> int:
    while at < len(text) and text[at] in " \t\r\n":
        at += 1
    return at


def _value(text: str, at: int) -> Node:
    opening = text[at]
    if opening == '"':
        value, end = scanstring(text, at + 1, True)
        return Node("string", at, end, value)
    if opening in "{[":
        return _container(text, at)
    for word, value in (("true", True), ("false", False), ("null", None)):
        if text.startswith(word, at):
            return Node("null" if value is None else "boolean", at, at + len(word), value)
    number = NUMBER.match(text, at)
    if number is None:
        raise JSONDecodeError("expected a value", text, at)
    return Node("number", at, number.end(), number.group())


def _container(text: str, start: int) -> Node:
    members, at, closing = [], _space(text, start + 1), "}" if text[start] == "{" else "]"
    while text[at] != closing:
        if members:
            if text[at] != ",":
                raise JSONDecodeError("expected a comma", text, at)
            at = _space(text, at + 1)
        name = None
        if closing == "}":
            if text[at] != '"':
                raise JSONDecodeError("expected a member name", text, at)
            name, at = scanstring(text, at + 1, True)
            at = _space(text, at)
            if text[at] != ":":
                raise JSONDecodeError("expected a colon", text, at)
            at = _space(text, at + 1)
        child = _value(text, at)
        members.append((name, child) if closing == "}" else child)
        at = _space(text, child.end)
    return Node("object" if closing == "}" else "array", start, at + 1, members)


def embedded(node: Node) -> Node | None:
    """The JSON object or array that a string holds as text, if any."""
    if node.kind != "string" or not node.value.lstrip().startswith(("{", "[")):
        return None
    try:
        return parse(node.value)
    except JSONDecodeError:
        return None


def step(path: str, name: str) -> str:
    """Extend a path. A member name that could itself be an identifier is not repeated."""
    return f"{path}.{name}" if FIELD_NAME.fullmatch(name) else f"{path}.(unprintable member)"


def _table(*groups: dict) -> dict:
    table = {}
    for group in groups:
        for kind, names in group.items():
            for name in names:
                if table.setdefault(name, kind) != kind:
                    raise ValueError(f"recording_fields.json classifies {name} twice")
    return table


FIELDS = _table(RULES["recording"], RULES["envelope"], RULES["reply"])
EVENTS = {kind: _table(groups) for kind, groups in RULES["events"].items()}
SPELLINGS = {"", *EVENTS, *RULES["spellings"]}


class StandIns:
    """Gives each distinct account value of one recording its stand-in."""

    def __init__(self):
        self._numbers = {}

    def _number(self, shape: tuple, value: str) -> int:
        seen = self._numbers.setdefault(shape, {})
        return seen.setdefault(value, len(seen) + 1)

    def identifier(self, text: str) -> str:
        """Keep the length, and whether it is a number. "", 0 and -1 say there is no identifier."""
        if text in ("", "0", "-1"):
            return text
        if UUID.fullmatch(text):
            return f"00000000-0000-4000-8000-{self._number(('uuid',), text):012d}"
        if text.isascii() and text.isdigit():
            number, width = self._number(("digits", len(text)), text), len(text)
            stand_in = str(number if width == 1 else 10 ** (width - 1) + number)
        else:
            number, width = self._number(("text", len(text)), text), len(text)
            stand_in = f"id{number:0{max(width - 2, 1)}d}"
        if len(stand_in) != width:
            raise ValueError("has no stand-in of its length left")
        return stand_in

    def amount(self, text: str) -> str:
        """Keep the sign, the digits before and after the point, and the zeros at both ends."""
        if text == "":
            return text
        if not PLAIN_DECIMAL.fullmatch(text):
            raise ValueError("is not a plain decimal amount")
        digits = [at for at, character in enumerate(text) if character in "123456789"]
        if not digits:
            return text
        first, last = digits[0], digits[-1] + 1
        significant = text[first:last].replace(".", "")
        before_point = len(text.partition(".")[0])
        exponent = before_point - first if first < before_point else before_point + 1 - first
        number = self._number(("amount", exponent, len(significant)), significant)
        if len(significant) == 1:
            stand_in = str(number)
        else:  # Count down from 99...9, leaving out numbers that end in zero.
            stand_in = str(10 ** len(significant) - number - (number - 1) // 9)
        if len(stand_in) != len(significant):
            raise ValueError("has no stand-in of its size left")
        point = before_point - first
        if 0 < point < len(stand_in) + 1 and "." in text[first:last]:
            stand_in = f"{stand_in[:point]}.{stand_in[point:]}"
        return text[:first] + stand_in + text[last:]


class Scrubber:
    """Scrubs one recording, and collects the places that no rule covers."""

    def __init__(self, allowed=(*PUBLIC, "identifier", "amount", "secret"), window=RECORDING_YEARS):
        self.allowed, self.window, self.stand_ins = allowed, window, StandIns()
        self.problems, self.changed = [], []
        self._kept, self._replaced = [], {}

    def scrub(self, text: str, path: str = "$") -> str:
        """The recording with stand-ins; everything that is not account data stays as written."""
        root = parse(text)
        if root.kind not in ("object", "array"):
            self.problems.append(f"{path} is not a JSON object or list")
            return text
        result = self._edit(text, root, path, None, "")
        for place, held, kept in self._kept:
            if any(self._repeats(kind, value, held, kept) for value, kind in self._replaced.items()):
                self.problems.append(f"{place} repeats a value that a stand-in replaced elsewhere")
        return result

    @staticmethod
    def _repeats(kind: str, value: str, held: str, kept: str) -> bool:
        """Whether a public field, which is classified as `held`, still shows an account value.

        A price or size that the order asked for may equal the one it got, so an amount counts
        only when text quotes it.
        """
        if len(value) < TELLING or (kind == "amount" and held != "text"):
            return False
        return re.search(rf"(?<![A-Za-z0-9]){re.escape(value)}(?![A-Za-z0-9])", kept) is not None

    def _edit(self, text, node, path, event, prefix):
        edits = []
        self._container(node, path, event, prefix, edits)
        for start, end, replacement in reversed(edits):
            text = text[:start] + replacement + text[end:]
        return text

    def _container(self, node, path, event, prefix, edits):
        if node.kind == "array":
            for index, child in enumerate(node.value):
                if child.kind in ("object", "array"):
                    self._container(child, f"{path}[{index}]", event, prefix, edits)
                else:
                    self.problems.append(f"{path}[{index}] is a bare value in a list that is not classified")
            return
        if event is None:
            kinds = [child.value for name, child in node.value if name == "e" and child.kind == "string"]
            if kinds:
                event, prefix = EVENTS.get(kinds[0]), ""
                if event is None:
                    self.problems.append(f"{path} is an event of a kind that is not classified")
                    return
        seen = set()
        for name, child in node.value:
            place = step(path, name)
            kind = (FIELDS if event is None else event).get(prefix + name)
            if name in seen:
                self.problems.append(f"{place} is repeated")
            elif kind is None:
                self.problems.append(f"{place} is not classified in recording_fields.json")
            elif kind not in self.allowed:
                self.problems.append(f"{place} holds account data, which a public recording never has")
            else:
                self._classified(child, place, kind, event, f"{prefix}{name}." if event is not None else "", edits)
            seen.add(name)

    def _classified(self, node, path, kind, event, prefix, edits):
        if kind == "public" and node.kind in ("object", "array"):
            self._container(node, path, event, prefix, edits)
        elif kind == "public" and (inner := embedded(node)) is not None:
            # A frame kept as text starts afresh: its own kind, or that of the event in its
            # envelope, says how to read it.
            text = self._edit(node.value, inner, path, None, "")
            if text != node.value:
                edits.append((node.start, node.end, json.dumps(text, ensure_ascii=False)))
        elif node.kind == "array":
            for index, child in enumerate(node.value):
                self._classified(child, f"{path}[{index}]", kind, event, prefix, edits)
        elif node.kind in ("string", "number"):
            if kind in PUBLIC:
                self._public(node, path, kind)
            else:
                self._replace(node, path, kind, edits)
        elif node.kind == "object" or (node.kind == "boolean" and kind != "public"):
            self.problems.append(f"{path} holds no value of the kind that it is classified as")

    def _public(self, node, path, kind):
        value = node.value
        self._kept.append((path, kind, value))
        if path.endswith(".raw"):
            self.problems.append(f"{path} holds a frame that is not readable JSON")
        elif kind == "enumeration" and value not in SPELLINGS and not SPELLING.fullmatch(value):
            self.problems.append(f"{path} does not look like an enumeration value")
        elif kind == "symbol" and value != "" and not SYMBOL.fullmatch(value):
            self.problems.append(f"{path} does not look like a symbol")
        elif kind == "public" and value not in ("", "true", "false") and not NUMBER.fullmatch(value):
            self.problems.append(f"{path} holds text, and is classified as a number or a boolean")
        elif kind == "text" and (re.search(r'[{}"]', value) or MIXED_WORD.search(value)):
            self.problems.append(f"{path} holds JSON or a word that could be an identifier")
        if any(not is_time(digits, self.window) for digits in LONG_DIGITS.findall(value)):
            self.problems.append(f"{path} is public but holds digits that could be an identifier")

    def _replace(self, node, path, kind, edits):
        try:
            if kind == "secret":
                value = node.value if is_placeholder(node.value) else PLACEHOLDER
            else:
                value = getattr(self.stand_ins, kind)(node.value)
        except ValueError as error:
            self.problems.append(f"{path} {error}")
            return
        if value != node.value:
            self.changed.append(path)
            self._replaced[node.value.lstrip("-") if kind == "amount" else node.value] = kind
            edits.append((node.start, node.end, value if node.kind == "number" else json.dumps(value)))


def is_placeholder(value: str) -> bool:
    """Whether a credential field holds an obvious stand-in."""
    return value == "" or value.startswith("synthetic") or re.fullmatch(r"<[A-Za-z ]+>", value) is not None


CREDENTIALS = {
    "a private key block": re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY"),
    "an authorization header": re.compile(
        r"(?i)\bauthorization\b[\"'\\]*\s*[:=]\s*[\"'\\]*(?:basic|bearer|digest|hmac)\s+\S"
        r"|\bx-mbx-apikey\b[\"'\\]*\s*[:=]\s*[\"'\\]*(?!synthetic)[a-z0-9]{6}"),
    "a signature": re.compile(r"(?i)\bsignature[\"'\\]*\s*[=:]\s*[\"'\\]*(?!synthetic|fixture|<)[a-z0-9+/%=_-]{16}"),
    "text shaped like an API key or a listen key": re.compile(
        # Binance issues 64 letters and digits. Hashes, and addresses on a blockchain, are
        # hexadecimal, in capitals or shorter.
        r"(?<![A-Za-z0-9])(?!0x[0-9a-fA-F]+\b)(?=(?:[A-Za-z]*[0-9]){4})"
        r"(?=[A-Za-z0-9]*[a-z])(?=[A-Za-z0-9]*[A-Zg-z])[A-Za-z0-9]{48,}"
        r"|/ws/[A-Za-z0-9]{20}"),
}
EMAIL = re.compile(r"[A-Za-z0-9._%+-]+@((?:[A-Za-z0-9-]+\.)+[A-Za-z]{2,})")
SAFE_DOMAIN = re.compile(r"(?i)(?:.*\.)?(?:test\.com|example\.(?:com|net|org)|test|example|invalid)")
IP_V4 = re.compile(r"(?<![\w.])(?:[0-9]{1,3}\.){3}[0-9]{1,3}(?!\w|\.[0-9])")
IP_V6 = re.compile(r"(?<![\w:.])(?=[0-9a-fA-F:]*:[0-9a-fA-F:]*:)[0-9a-fA-F:]{6,}(?![\w:])")


# A recording holds no hashes, and an order ID is shorter, so there any run this long is a key
# or a signature.
LONG_RUN = re.compile(r"[A-Za-z0-9]{48,}")


def credential_matches(text: str):
    """Where `text` seems to hold something that must never be committed, and what."""
    for name, pattern in CREDENTIALS.items():
        yield from ((match.start(), name) for match in pattern.finditer(text))
    for mail in EMAIL.finditer(text):
        if not SAFE_DOMAIN.fullmatch(mail.group(1)):
            yield mail.start(), "an email address"
    for match in [*IP_V4.finditer(text), *IP_V6.finditer(text)]:
        try:
            if ipaddress.ip_address(match.group()).is_global:
                yield match.start(), "an IP address"
        except ValueError:
            continue


def credentials(text: str, recorded: bool = False) -> list:
    """What `text` seems to hold that must never be committed."""
    found = list(dict.fromkeys(name for _, name in credential_matches(text)))
    if recorded and not found and LONG_RUN.search(text):
        found.append("text as long as a key or a signature")
    return found


def credential_places(node: Node, path: str = "$", recorded: bool = False):
    """Every place in a JSON value, or in JSON it holds as text, that could hold a credential."""
    members = []
    if node.kind == "object":
        for name, child in node.value:
            place = step(path, name)
            members.append((place, child))
            yield from ((f"{place} (the name)", found) for found in credentials(name, recorded))
            bare = re.sub(r"[^a-z]", "", name.lower())
            if bare in SECRET_NAMES and child.kind in ("string", "number") and not (
                    is_placeholder(child.value) or (bare == "authorization" and PROSE.fullmatch(child.value))):
                yield place, "a credential field that is not a placeholder"
    elif node.kind == "array":
        members = [(f"{path}[{index}]", child) for index, child in enumerate(node.value)]
    elif node.kind == "string":
        if (inner := embedded(node)) is not None:
            yield from ((path, found) for found in credentials(node.value))
            yield from credential_places(inner, path, recorded)
        else:
            yield from ((path, found) for found in credentials(node.value, recorded))
    for place, child in members:
        yield from credential_places(child, place, recorded)
