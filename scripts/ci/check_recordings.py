# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Refuse fixtures and quoted recordings that could hold a credential or account data.

Without arguments, check this repository. With `--scrub NAME`, read a recording from
standard input and write what may be committed as tests/fixtures/NAME to standard output.
Both work offline and never print a value they refuse.
"""

import argparse
from json.decoder import JSONDecodeError
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import recordings  # noqa: E402  (found beside this file, however it is started)

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = "tests/fixtures"
TEXT_ROOTS = ("*.md", "docs", "examples", "schema", "scripts", "src", "tests")
DATE = r"\d{4}-\d{2}-\d{2}"
# The first recording in this repository is younger than this. A test clock is older, or a
# plain number: only a named time in quoted JSON is taken for a recorded one.
FIRST_RECORDING_MS = 1_790_812_800_000
TIMES = ("E", "T", "O", "W", "time", "createTime", "updateTime", "transactTime", "workingTime", "serverTime")
QUOTED_TIME = re.compile(
    rf"\"(?:{'|'.join(TIMES)})\\?\"\s*:\s*\\?\"?([0-9][0-9_]{{12,}})")
QUOTED_SECRET = re.compile(
    r"(?i)\"(?:listenKey|listenToken|apiKey|secretKey|token|signature)\\?\"\s*:\s*\\?\""
    r"(?!synthetic|[a-z]+(?:-[a-z]+)+\\?\")[^\"\\<{]{16,}")
HOST = re.compile(r"(?i)(?:[a-z0-9-]+\.)*binance[a-z]*\.[a-z]+")


def declared(name: str):
    """How recording_fields.json declares a fixture of this name, or None."""
    for kind, patterns in recordings.RULES["fixtures"].items():
        for pattern in patterns:
            if re.fullmatch(re.escape(pattern).replace("<date>", DATE), name):
                return kind
    return None


def is_recorded_time(digits: str) -> bool:
    """Whether epoch digits, in milliseconds or microseconds, are as young as the recordings."""
    digits = digits.replace("_", "")
    return len(digits) in (13, 16) and int(digits[:13]) >= FIRST_RECORDING_MS


def text_problems(text: str):
    """Credentials in any text, by line."""
    if not recordings.credentials(text) and not QUOTED_SECRET.search(text):
        return
    for number, line in enumerate(text.splitlines(), 1):
        for found in recordings.credentials(line):
            yield f"line {number}: {found}"
        if QUOTED_SECRET.search(line):
            yield f"line {number}: a credential field that is not a placeholder"


def quoted_problems(text: str):
    """Recordings quoted outside tests/fixtures, where no rule can vouch for their fields."""
    for number, line in enumerate(text.splitlines(), 1):
        if any(is_recorded_time(digits) for digits in QUOTED_TIME.findall(line)):
            yield f"line {number}: quotes a recorded event; keep the recording in {FIXTURES}"


def recorded_events(node, path="$", documented=False):
    """Events and replies in a synthetic file whose time says that they were recorded.

    Binance's own examples may be as young: a reply below a `source` address is one of them.
    """
    if node.kind == "object":
        members = dict(node.value)
        source = members.get("source")
        documented |= source is not None and source.kind == "string" and source.value.startswith("https://")
        if (not documented or "e" in members) and any(
                name in TIMES and child.kind in ("string", "number") and is_recorded_time(child.value)
                for name, child in node.value):
            yield path, node
            return
        for name, child in node.value:
            yield from recorded_events(child, recordings.step(path, name), documented)
    elif node.kind == "array":
        for index, child in enumerate(node.value):
            yield from recorded_events(child, f"{path}[{index}]", documented)


def scrubbed(kind: str, text: str):
    """The text as it may be committed, and every reason why it may not be."""
    allowed = recordings.PUBLIC if kind == "public" else (*recordings.PUBLIC, "identifier", "amount", "secret")
    scrubber = recordings.Scrubber(allowed)
    result = scrubber.scrub(text)
    problems, root = scrubber.problems, recordings.parse(text)
    members = dict(root.value) if root.kind == "object" else {}
    credentialed = members.get("credentialed")
    if credentialed is None or credentialed.value is not (kind == "account"):
        problems.append(f"$.credentialed must be {str(kind == 'account').lower()} in a recording declared {kind}")
    if kind == "account":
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
    yield from (f"{place}: {found}" for place, found in recordings.credential_places(root))
    if kind == "synthetic":
        for path, node in recorded_events(root):
            yield from account_problems(text[node.start:node.end], path)
    elif kind is not None:
        _, problems, changed = scrubbed(kind, text)
        yield from problems
        yield from (f"{place} is not a stand-in" for place in changed)


def account_problems(text: str, path: str):
    """Why one recorded event must not be committed."""
    scrubber = recordings.Scrubber()
    scrubber.scrub(text, path)
    yield from scrubber.problems
    yield from (f"{place} is not a stand-in" for place in scrubber.changed)


def check(root: Path) -> list:
    """Every problem in the repository at `root`, each naming its file."""
    problems = []
    fixtures = root / FIXTURES
    for path in sorted(path for path in fixtures.rglob("*") if path.is_file() or path.is_symlink()):
        name = path.relative_to(fixtures).as_posix()
        problems += (f"{FIXTURES}/{name}: {found}" for found in dict.fromkeys(fixture_problems(name, path.read_bytes())))
    for pattern in TEXT_ROOTS:
        for top in sorted(root.glob(pattern)):
            for path in sorted(top.rglob("*")) if top.is_dir() else [top]:
                if not path.is_file() or fixtures in path.parents or "__pycache__" in path.parts:
                    continue
                text, name = path.read_text(encoding="utf-8", errors="replace"), path.relative_to(root)
                problems += (f"{name}: {found}" for found in text_problems(text))
                if name.parts[0] != "schema":
                    problems += (f"{name}: {found}" for found in quoted_problems(text))
    return problems


def scrub_stream(name: str) -> int:
    """Scrub standard input for tests/fixtures/`name`, or write nothing and say why."""
    kind = declared(name)
    if kind not in ("public", "account"):
        print(f"{name} is not declared as a recording", file=sys.stderr)
        return 1
    try:
        result, problems, _ = scrubbed(kind, sys.stdin.buffer.read().decode("utf-8"))
        problems = problems or list(fixture_problems(name, result.encode("utf-8")))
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
