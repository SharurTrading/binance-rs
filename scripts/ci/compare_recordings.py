# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Report what Binance changed between an older and a newer recording of the same run.

Compares the events and replies: their fields, field order, types, order of arrival and
enumeration spellings. Times, prices and stand-ins differ in every run and are ignored, and
so is the text that the recorder itself wrote around the events. Works offline.
"""

import argparse
from json.decoder import JSONDecodeError
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import recordings  # noqa: E402  (found beside this file, however it is started)

# The recordings of 2026-12-12 name their replies instead of listing them as events.
NAMED_REPLIES = {
    "place": "order.place", "modify": "order.modify", "cancel": "order.cancel",
    "algoPlaceResponse": "POST algoOrder", "algoQueryResponse": "GET algoOrder", "algoUpdate": None,
}


def members(node) -> dict:
    """The members of an object, and nothing for any other value."""
    return dict(node.value) if node.kind == "object" else {}


def events(node, place=""):
    """Each event as (what it is, whether a reply, its JSON), in the order of the recording."""
    for name, child in members(node).items():
        if name == "events" and child.kind == "array":
            for entry in child.value:
                fields = members(entry)
                body = recordings.embedded(fields["raw"]) if "raw" in fields else None
                if body is None:
                    raise ValueError("an event without a readable frame")
                reply = fields.get("reply")
                yield (kind(body) if reply is None else reply.value), reply is not None, body
        elif name in NAMED_REPLIES and child.kind == "object":
            label = NAMED_REPLIES[name]
            yield label or kind(child), label is not None, child
        elif name == "evidence":
            yield f"listing {place}".rstrip(), True, child
        elif child.kind == "object":
            yield from events(child, f"{place} {name}".strip())


def kind(body) -> str:
    """The event kind that a frame states."""
    stated = members(body).get("e")
    return stated.value if stated is not None and stated.kind == "string" else "frame without a kind"


class Shape:
    """What a value looks like apart from its data, by field."""

    def __init__(self, body):
        self.types, self.orders, self.spellings = {}, {}, {}
        event = recordings.EVENTS.get(kind(body))
        self._read(body, "", event if event is not None else recordings.FIELDS, event is not None)

    def _read(self, node, path, classes, nested):
        self.types.setdefault(path, set()).add(node.kind)
        if node.kind == "array":
            for child in node.value:
                self._read(child, f"{path}[]", classes, nested)
        elif node.kind == "object":
            self.orders.setdefault(path, set()).add(tuple(name for name, _ in node.value))
            for name, child in node.value:
                self._read(child, recordings.step(path, name).lstrip("."), classes, nested)
        elif node.kind == "string":
            plain = path.replace("[]", "")
            if classes.get(plain if nested else plain.rpartition(".")[2]) == "enumeration":
                self.spellings.setdefault(path, set()).add(node.value)


def field_differences(label: str, old: Shape, new: Shape):
    """Fields that came, went, moved or changed type."""
    for path in new.types.keys() - old.types.keys():
        if not path.endswith("[]"):
            yield f"{label}: added field {path}"
    for path in old.types.keys() - new.types.keys():
        if not path.endswith("[]"):
            yield f"{label}: removed field {path}"
    for path in old.types.keys() & new.types.keys():
        if old.types[path] != new.types[path]:
            before, after = (" or ".join(sorted(shape.types[path])) for shape in (old, new))
            yield f"{label}: {path or 'the value'} changed type from {before} to {after}"
    for path in old.orders.keys() & new.orders.keys():
        common = set().union(*old.orders[path]) & set().union(*new.orders[path])
        before, after = ({tuple(name for name in order if name in common) for order in shape.orders[path]}
                         for shape in (old, new))
        if not before & after:
            yield f"{label}: the fields of {path or 'the value'} changed order"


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
    """Tell the second event of a kind from the first."""
    seen = {}
    for label in labels:
        seen[label] = seen.get(label, 0) + 1
        yield label if seen[label] == 1 else f"{label} #{seen[label]}"


def differences(old, new) -> list:
    """Every difference between two parsed recordings."""
    sides = []
    for recording in (old, new):
        found = list(events(recording))
        if not found:
            raise ValueError("a recording without events")
        labels = numbered(label for label, _, _ in found)
        sides.append([(label, reply, Shape(body)) for label, (_, reply, body) in zip(labels, found)])
    report = []
    # A reply and an event travel on different connections, so only the order on each one counts.
    for replies in (True, False):
        report += order_differences(*([label for label, reply, _ in side if reply is replies] for side in sides))
    shapes = [{label: shape for label, _, shape in side} for side in sides]
    for label in shapes[0]:
        if label in shapes[1]:
            report += sorted(field_differences(label, shapes[0][label], shapes[1][label]))
    spellings = []
    for side in shapes:
        known = {}
        for label, shape in side.items():
            for path, values in shape.spellings.items():
                known.setdefault((label.partition(" #")[0], path), set()).update(values)
        spellings.append(known)
    known_labels = {label.partition(" #")[0] for label in shapes[0]}
    for (label, path), values in spellings[1].items():
        if label in known_labels:
            new_values = sorted(values - spellings[0].get((label, path), set()))
            report += (f"{label}: new spelling {value!r} in {path}" for value in new_values)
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
