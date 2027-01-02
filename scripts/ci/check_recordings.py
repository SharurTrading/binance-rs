# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Refuse fixtures and quoted recordings that could hold a credential or account data.

Without arguments, check this repository. With `--scrub NAME`, read a recording from
standard input and write what may be committed as tests/fixtures/NAME to standard output.
Both work offline and never print a value they refuse.
"""

import argparse
from datetime import date
from json.decoder import JSONDecodeError
from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import recordings  # noqa: E402  (found beside this file, however it is started)

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = "tests/fixtures"
DATE = r"\d{4}-\d{2}-\d{2}"
# Fields that say when something happened. A delivery or listing date is in no recorded event.
TIME_NAME = r"[ETOW]|[A-Za-z]*[Tt]ime(?:stamp)?|[A-Za-z]+(?:At|UnixSeconds)"
QUOTED_TIME = re.compile(rf"\"(?:{TIME_NAME})\\?\"\s*:\s*\\?\"?([0-9][0-9_]{{9,}})")
QUOTED_SECRET = re.compile(
    r"(?i)\"(?:listenKey|listenToken|apiKey|secretKey|token|signature)\\?\"\s*:\s*\\?\""
    r"(?!synthetic|[a-z]+(?:-[a-z]+)+\\?\")[^\"\\<{]{16,}")
# Every account recording says so, because nobody can tell a stand-in from a real value.
STAND_INS = "Account identifiers and amounts are stand-ins."
HOST = re.compile(r"(?i)(?:[a-z0-9-]+\.)*binance[a-z]*\.[a-z]+")


def declared(name: str):
    """How recording_fields.json declares a fixture of this name, or None."""
    for kind, patterns in recordings.RULES["fixtures"].items():
        for pattern in patterns:
            if re.fullmatch(re.escape(pattern).replace("<date>", DATE), name):
                return kind if kind == "synthetic" or is_date(re.search(DATE, name).group()) else None
    return None


def is_date(text: str) -> bool:
    """Whether the calendar has this day."""
    try:
        return bool(date.fromisoformat(text))
    except ValueError:
        return False


def is_recorded_time(digits: str) -> bool:
    """Whether epoch digits are as young as the recordings, and not from a documented example.

    A test clock is older, or a plain number.
    """
    digits = digits.replace("_", "")
    return recordings.is_time(digits) and digits not in recordings.RULES["documentedTimes"]


def line(text: str, offset: int) -> str:
    """Name the line at `offset`."""
    return f"line {text.count(chr(10), 0, offset) + 1}"


def text_problems(text: str):
    """Credentials in any text. A name and its value may stand on different lines."""
    for offset, found in recordings.credential_matches(text):
        yield f"{line(text, offset)}: {found}"
    for match in QUOTED_SECRET.finditer(text):
        yield f"{line(text, match.start())}: a credential field that is not a placeholder"


def quoted_problems(text: str):
    """Recordings quoted outside tests/fixtures, where no rule can vouch for their fields."""
    for match in QUOTED_TIME.finditer(text):
        if is_recorded_time(match.group(1)):
            yield f"{line(text, match.start())}: quotes a recorded event; keep the recording in {FIXTURES}"


def synthetic_problems(text, node, path="$"):
    """Why `node`, a value in the JSON `text` of a synthetic file, must not be committed.

    The recorded events and replies there are a case that says so, and any object with a time
    as young as the recordings. Both may also be held as text.
    """
    if node.kind == "string":
        if (inner := recordings.embedded(node)) is not None:
            yield from synthetic_problems(node.value, inner, path)
        elif any(quoted_problems(node.value)):
            yield f"{path} quotes a recorded event in other text, where its fields cannot be checked"
    elif node.kind == "array":
        for index, child in enumerate(node.value):
            yield from synthetic_problems(text, child, f"{path}[{index}]")
    elif node.kind == "object":
        names = {name for name, _ in node.value}
        says_so = any(name == "provenance" and str(child.value).startswith("recorded") for name, child in node.value)
        if (says_so and "response" not in names) or any(
                re.fullmatch(TIME_NAME, name) and child.kind in ("string", "number") and is_recorded_time(child.value)
                for name, child in node.value):
            yield from account_problems(text, node, path)
            return
        for name, child in node.value:
            check_child = account_problems if says_so and name == "response" else synthetic_problems
            yield from check_child(text, child, recordings.step(path, name))


def scrubbed(name: str, text: str):
    """The text as it may be committed as tests/fixtures/`name`, and every reason why it may not be."""
    kind = declared(name)
    allowed = recordings.PUBLIC if kind == "public" else (*recordings.PUBLIC, "identifier", "amount", "secret")
    scrubber = recordings.Scrubber(allowed, recordings.times_around(re.search(DATE, name).group()))
    result = scrubber.scrub(text)
    problems, root = scrubber.problems, recordings.parse(text)
    members = dict(root.value) if root.kind == "object" else {}
    credentialed = members.get("credentialed")
    if credentialed is None or credentialed.value is not (kind == "account"):
        problems.append(f"$.credentialed must be {str(kind == 'account').lower()} in a recording declared {kind}")
    if kind == "account":
        scrub = members.get("scrub")
        if scrub is None or not str(scrub.value).startswith(STAND_INS):
            problems.append(f"$.scrub must begin with {STAND_INS!r}")
        hosts = [host.lower() for host in HOST.findall(text)]
        if not hosts or any("demo" not in host and "testnet" not in host for host in hosts):
            problems.append("an account recording names its Demo endpoint, and no production one")
    return result, problems, scrubber.changed


def fixture_problems(name: str, data: bytes):
    """Why a file must not be committed as tests/fixtures/`name`."""
    kind = declared(name)
    if kind is None:
        yield "is not declared synthetic, public or account in scripts/ci/recording_fields.json"
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        yield "is not UTF-8 text"
        return
    yield from text_problems(text)
    try:
        root = recordings.parse(text)
    except JSONDecodeError:
        yield "is not readable JSON"
        return
    yield from (f"{place}: {found}" for place, found in recordings.credential_places(
        root, recorded=kind != "synthetic"))
    if kind == "synthetic":
        yield from synthetic_problems(text, root)
    elif kind is not None:
        _, problems, changed = scrubbed(name, text)
        yield from problems
        yield from (f"{place} is not a stand-in" for place in changed)


def account_problems(text, node, path):
    """Why `node`, one recorded event or reply in the JSON `text`, must not be committed."""
    scrubber = recordings.Scrubber()
    held_as_text = recordings.embedded(node) is not None
    scrubber.scrub(node.value if held_as_text else text[node.start:node.end], path)
    yield from scrubber.problems
    yield from (f"{place} is not a stand-in" for place in scrubber.changed)


def check(root: Path) -> list:
    """Every problem in the repository at `root`, each naming its file."""
    problems = []
    fixtures = root / FIXTURES
    for path in sorted(path for path in fixtures.rglob("*") if path.is_file() or path.is_symlink()):
        name = path.relative_to(fixtures).as_posix()
        problems += (f"{FIXTURES}/{name}: {found}" for found in dict.fromkeys(fixture_problems(name, path.read_bytes())))
    for name in committable(root):
        path = root / name
        if path.is_symlink() or not path.is_file() or fixtures in path.parents:
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        found = [*text_problems(text), *([] if name.startswith("schema/") else quoted_problems(text))]
        problems += (f"{name}: {one}" for one in dict.fromkeys(found))
    return problems


def committable(root: Path) -> list:
    """Every file that is or could be committed. What Git ignores, such as `.env`, is not read."""
    listed = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        check=True, capture_output=True, text=True).stdout
    return sorted(filter(None, listed.split("\0")))


def scrub_stream(name: str) -> int:
    """Scrub standard input for tests/fixtures/`name`, or write nothing and say why."""
    if declared(name) not in ("public", "account"):
        print(f"{name} is not declared as a recording", file=sys.stderr)
        return 1
    try:
        result, problems, _ = scrubbed(name, sys.stdin.buffer.read().decode("utf-8"))
        problems = dict.fromkeys([*problems, *fixture_problems(name, result.encode("utf-8"))])
    except ValueError as error:  # Name the kind of failure only: some messages quote the input.
        result, problems = "", [f"cannot be read ({type(error).__name__})"]
    for problem in problems:
        print(f"{name}: {problem}", file=sys.stderr)
    if not problems:
        sys.stdout.buffer.write(result.encode("utf-8"))
    return 1 if problems else 0


def main(argv=None) -> int:
    """Return 0 when nothing was found, and 1 otherwise."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--scrub", metavar="NAME", help="scrub standard input into the fixture NAME")
    args = parser.parse_args(argv)
    if args.scrub is not None:
        return scrub_stream(args.scrub)
    problems = check(ROOT)
    for problem in problems:
        print(problem)
    print(f"{len(problems)} problem(s) in the recordings." if problems else "Recordings are safe to commit.")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
