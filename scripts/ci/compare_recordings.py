# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Report what Binance changed between an older and a newer recording of the same run.

Compares the events and replies: which ones came and in which order, each one's fields,
field order, types, enumeration values, true and false, codes, messages and HTTP status, and
how the same number is written. An event is known by its kind and the state it reports, so a
fill that arrives before its order's NEW report is a change of order.

Ignores times, other numbers and stand-ins, which differ in every run, and the text that the
recorder itself wrote around the events. A listing holds other markets every day, so only
values that no market had before count there. Works offline.
"""

import argparse
from collections import Counter
from dataclasses import dataclass
from decimal import Decimal
from json.decoder import JSONDecodeError
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import recordings  # noqa: E402  (found beside this file, however it is started)

LISTING = "listing "
# The recordings of 2026-12-12 name their replies instead of listing them as events.
NAMED_REPLIES = {
    "place": "order.place", "modify": "order.modify", "cancel": "order.cancel",
    "algoPlaceResponse": "POST algoOrder", "algoQueryResponse": "GET algoOrder", "algoUpdate": None,
}

# Binance reports every state of an order as the same kind of event; these fields tell them apart.
STATES = {
    "ORDER_TRADE_UPDATE": ("o.x", "o.X"), "ALGO_UPDATE": ("o.X",), "executionReport": ("x", "X"),
    "ACCOUNT_UPDATE": ("a.m",),
}


@dataclass(frozen=True)
class Event:
    """One event, reply or listing of a recording."""

    kind: str
    reply: bool
    body: recordings.Node
    http_status: str | None = None

    def label(self) -> str:
        """The kind, and the state that an event reports."""
        states = [] if self.reply else [field(self.body, path) for path in STATES.get(self.kind, ())]
        return f"{self.kind} {'/'.join(states)}" if states else self.kind


def field(node, path: str) -> str:
    """The text of a nested field, or "?" where it is missing."""
    for name in path.split("."):
        node = members(node).get(name) if node is not None else None
    return "?" if node is None or node.kind in ("object", "array") else str(node.value)


def members(node) -> dict:
    """The members of an object, and nothing for any other value."""
    return dict(node.value) if node.kind == "object" else {}


def events(node, place=""):
    """Each event in the order of the recording."""
    for name, child in members(node).items():
        if name == "events" and child.kind == "array":
            for entry in child.value:
                fields = members(entry)
                body = recordings.embedded(fields["raw"]) if "raw" in fields else None
                if body is None:
                    raise ValueError("an event without a readable frame")
                reply, status = fields.get("reply"), fields.get("httpStatus")
                yield Event(kind(body) if reply is None else reply.value, reply is not None, body,
                            None if status is None else str(status.value))
        elif name in NAMED_REPLIES and child.kind == "object":
            label = NAMED_REPLIES[name]
            yield Event(label or kind(child), label is not None, child)
        elif name == "evidence":
            yield Event(f"{LISTING}{place}".rstrip(), True, child)
        elif child.kind == "object":
            yield from events(child, f"{place} {name}".strip())


def kind(body) -> str:
    """The event kind that a frame states."""
    stated = members(body).get("e")
    return stated.value if stated is not None and stated.kind == "string" else "frame without a kind"


class Shape:
    """What a value looks like apart from the data that differs in every run, by field."""

    def __init__(self, body):
        self.types, self.orders, self.constants, self.numbers = {}, {}, {}, {}
        # How many objects a path has, and in how many of them each field is present.
        self.rows, self.present = Counter(), Counter()
        event = recordings.EVENTS.get(kind(body))
        self._read(body, "", event if event is not None else recordings.FIELDS, event is not None)

    def _read(self, node, path, classes, nested):
        self.types.setdefault(path, set()).add("empty string" if node.value == "" else node.kind)
        if node.kind == "array":
            for child in node.value:
                self._read(child, f"{path}[]", classes, nested)
        elif node.kind == "object":
            self.rows[path] += 1
            self.orders.setdefault(path, set()).add(tuple(name for name, _ in node.value))
            for name, child in node.value:
                place = recordings.step(path, name).lstrip(".")
                self.present[path, place] += 1
                self._read(child, place, classes, nested)
        elif node.kind != "null":
            plain = path.replace("[]", "")
            held = classes.get(plain if nested else plain.rpartition(".")[2])
            if node.kind == "boolean":
                self.constants.setdefault(path, set()).add(str(node.value).lower())
            elif held in ("enumeration", "text") or plain.rpartition(".")[2] == "code":
                self.constants.setdefault(path, set()).add(node.value)
            elif recordings.PLAIN_DECIMAL.fullmatch(node.value):
                self.numbers.setdefault(path, {}).setdefault(Decimal(node.value), set()).add(node.value)

    def optional(self) -> set:
        """The fields that only some of the objects at their place have."""
        return {place for (path, place), count in self.present.items() if count < self.rows[path]}


def field_differences(label: str, old: Shape, new: Shape):
    """Fields that came, went, moved or changed type."""
    for path in new.types.keys() - old.types.keys():
        if not path.endswith("[]"):
            yield f"{label}: added field {path}"
    for path in old.types.keys() - new.types.keys():
        if not path.endswith("[]"):
            yield f"{label}: removed field {path}"
    common = old.types.keys() & new.types.keys()
    for path in common:
        if old.types[path] != new.types[path]:
            before, after = (" or ".join(sorted(shape.types[path])) for shape in (old, new))
            yield f"{label}: {path or 'the value'} changed type from {before} to {after}"
    for path in common & (new.optional() - old.optional()):
        yield f"{label}: field {path} is missing from some rows"
    for path in common & (old.optional() - new.optional()):
        yield f"{label}: field {path} is now in every row"
    for path in old.orders.keys() & new.orders.keys():
        if any(moved(order, old.orders[path]) for order in new.orders[path]):
            yield f"{label}: the fields of {path or 'the value'} changed order"


def moved(order: tuple, known: set) -> bool:
    """Whether fields come in an order that none of the known objects most like this one had."""
    def likeness(other):
        return set(other) == set(order), len(set(other) & set(order))

    closest = max(map(likeness, known))
    return not any(
        [name for name in order if name in other] == [name for name in other if name in order]
        for other in known if likeness(other) == closest)


def value_differences(label: str, old: Shape, new: Shape, ignored=()):
    """Values that Binance chose and that should not differ between two runs."""
    listing = label.startswith(LISTING)
    for path in old.constants.keys() & new.constants.keys() - set(ignored):
        before, after = old.constants[path], new.constants[path]
        came, went = sorted(after - before), [] if listing else sorted(before - after)
        if len(before) == len(after) == 1 and came:
            yield f"{label}: {path} changed from {min(before)!r} to {came[0]!r}"
        else:
            yield from (f"{label}: new value {value!r} in {path}" for value in came)
            yield from (f"{label}: no value {value!r} in {path} any more" for value in went)
    for path in old.numbers.keys() & new.numbers.keys():
        for number in old.numbers[path].keys() & new.numbers[path].keys():
            before, after = old.numbers[path][number], new.numbers[path][number]
            if after - before:
                yield f"{label}: {path} writes {min(before)} as {min(after - before)}"


def order_differences(old: list, new: list):
    """Events that came, went or arrived in another order."""
    for label in new:
        if label not in old:
            yield f"added event {label}"
    for label in old:
        if label not in new:
            yield f"removed event {label}"
    before, after = [label for label in old if label in new], [label for label in new if label in old]
    if before != after:
        yield f"events changed order from {', '.join(before)} to {', '.join(after)}"


def numbered(labels):
    """Tell the second event of a label from the first."""
    seen = {}
    for label in labels:
        seen[label] = seen.get(label, 0) + 1
        yield label if seen[label] == 1 else f"{label} #{seen[label]}"


def renamed(old: dict, new: dict):
    """Pairs of events of one kind whose states only one of the recordings has, in order."""
    known = [{event.label() for event in side.values()} for side in (old, new)]
    gone = [event for event in old.values() if event.label() not in known[1]]
    for event in [event for event in new.values() if event.label() not in known[0]]:
        before = next((one for one in gone if (one.kind, one.reply) == (event.kind, event.reply)), None)
        if before is not None:
            gone.remove(before)
            yield before, event


def differences(old, new) -> list:
    """Every difference between two parsed recordings."""
    sides = []
    for recording in (old, new):
        found = list(events(recording))
        if not found:
            raise ValueError("a recording without events")
        sides.append(dict(zip(numbered(event.label() for event in found), found)))
    report = []
    # A reply and an event travel on different connections, so only the order on each one counts.
    for replies in (True, False):
        report += order_differences(*([label for label, event in side.items() if event.reply is replies] for side in sides))
    pairs = [(label, event, sides[1][label], ()) for label, event in sides[0].items() if label in sides[1]]
    pairs += [(event.kind, before, event, STATES.get(event.kind, ())) for before, event in renamed(*sides)]
    for label, before, after, ignored in pairs:
        if None not in (before.http_status, after.http_status) and before.http_status != after.http_status:
            report.append(f"{label}: HTTP status changed from {before.http_status} to {after.http_status}")
        shapes = Shape(before.body), Shape(after.body)
        report += sorted([*field_differences(label, *shapes), *value_differences(label, *shapes, ignored)])
    return report


def main(argv=None) -> int:
    """Return 0 when the recordings agree, 1 when they differ, and 2 when one cannot be read."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("older", type=Path)
    parser.add_argument("newer", type=Path)
    parser.add_argument("--only", metavar="MARKET", help="compare one member, such as usdm, where a file has it")
    args = parser.parse_args(argv)
    sides = []
    for path in (args.older, args.newer):
        try:
            recording = recordings.parse(path.read_text(encoding="utf-8"))
        except JSONDecodeError:
            print(f"{path}: not readable JSON", file=sys.stderr)
            return 2
        except (OSError, UnicodeDecodeError) as error:
            print(f"{path}: {type(error).__name__}", file=sys.stderr)
            return 2
        sides.append(recording)
    if args.only is not None:
        if not any(args.only in members(side) for side in sides):
            print(f"neither recording has a member {args.only}", file=sys.stderr)
            return 2
        sides = [members(side).get(args.only, side) for side in sides]
    try:
        report = differences(*sides)
    except ValueError as error:
        print(f"cannot compare {error}", file=sys.stderr)
        return 2
    for line in report:
        print(line)
    print(f"{len(report)} difference(s)." if report else "No differences.")
    return 1 if report else 0


if __name__ == "__main__":
    sys.exit(main())
