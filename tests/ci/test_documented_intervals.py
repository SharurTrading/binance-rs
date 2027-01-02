# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Every time range that a pinned operation documents is checked before sending."""
import json
from pathlib import Path
import re
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts/codegen'))
import generate  # noqa: E402

# The ways Binance's notes state how far apart `startTime` and `endTime` may be.
# What a read returns when `startTime` is left out is not one: there is no range to check.
BETWEEN = re.compile(
    r'time between `?startTime|interval between `?startTime|difference between `startTime'
    r'|between parameter `startTime|query time (?:period|range) must|query range'
    r'|`startTime` and `endTime` cannot|Less than 24 hours between|between startTime and endTime'
    r'|(?<!startTime` is not sent, )data within \d+ days before `endTime`', re.IGNORECASE)


def documented():
    """Each (fact file, product, operation) whose pinned notes state a time range."""
    for path in sorted((ROOT / 'schema').glob('*.json')):
        found = re.fullmatch(r'(.+)-(?:rest|ws)\.json', path.name)
        if not found:
            continue
        for op in json.loads(path.read_text())['operations']:
            if BETWEEN.search(op.get('x-parameters-notes') or ''):
                yield path.name, found[1].replace('-', '_'), op['operationId']


class DocumentedIntervals(unittest.TestCase):
    def test_every_documented_time_range_is_validated(self):
        products = set()
        for name, product, operation in documented():
            products.add(product)
            source = (generate.product_root(product) / 'validation.rs').read_text()
            with self.subTest(facts=name, operation=operation):
                self.assertIn(f'"{operation}"', source)
        self.assertLessEqual(
            {'usdm', 'coinm', 'spot', 'margin', 'portfolio_margin', 'portfolio_margin_pro',
             'convert', 'wallet', 'sub_account'}, products)


if __name__ == '__main__':
    unittest.main()
