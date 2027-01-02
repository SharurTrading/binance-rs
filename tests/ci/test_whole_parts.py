# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""A model that reads a part of a reply whole reads it into zeroizing storage."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
# `whole_part` takes its reader from src/core/whole.rs, whose only visible function returns
# zeroizing storage. wire.rs reads single documented fields, such as an amount, which
# SECURITY.md names as an exception.
READERS = {'src/core/wire.rs'}


class WholeParts(unittest.TestCase):
    def test_only_whole_part_reads_a_part_whole(self):
        found = []
        for path in [*(ROOT / 'src').rglob('*.rs'), *(ROOT / 'scripts/codegen').glob('*.py')]:
            name = path.relative_to(ROOT).as_posix()
            if name not in READERS and re.search(r'\bValue::deserialize\b', path.read_text()):
                found.append(name)
        self.assertEqual([], sorted(found), 'use crate::core::decode::whole_part')


if __name__ == '__main__':
    unittest.main()
