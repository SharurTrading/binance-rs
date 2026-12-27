# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""The Sub Account product stays limited to transfers and what they need to read."""
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]


class SubAccountScope(unittest.TestCase):
    def test_only_the_reviewed_operations_are_exposed(self):
        coverage = json.loads((ROOT / 'schema/sub-account-coverage.json').read_text())
        self.assertEqual(
            {(op['method'], op['path']) for op in coverage['rest']},
            {
                ('GET', '/sapi/v1/sub-account/list'),
                ('POST', '/sapi/v1/sub-account/universalTransfer'),
                ('GET', '/sapi/v1/sub-account/universalTransfer'),
                ('GET', '/sapi/v4/sub-account/assets'),
                ('GET', '/sapi/v2/sub-account/futures/account'),
            })


if __name__ == '__main__':
    unittest.main()
