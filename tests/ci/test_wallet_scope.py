# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Withdrawal routes stay excluded, and weight scopes follow the pinned evidence."""
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]


class WalletScope(unittest.TestCase):
    def test_external_withdrawals_are_excluded(self):
        coverage = json.loads((ROOT / 'schema/wallet-coverage.json').read_text())
        forbidden = {
            '/sapi/v1/capital/withdraw/apply',
            '/sapi/v1/capital/withdraw/cancel',
            '/sapi/v1/localentity/withdraw/apply',
            '/sapi/v1/localentity/broker/withdraw/apply',
            '/sapi/v1/account/enableFastWithdrawSwitch',
            '/sapi/v1/account/disableFastWithdrawSwitch',
            '/sapi/v1/capital/withdraw/address/list',
            '/sapi/v1/addressVerify/list',
        }
        self.assertFalse(forbidden & {op['path'] for op in coverage['rest']})
        self.assertEqual(forbidden, {op['path'] for op in coverage['excluded']})
        for op in coverage['excluded']:
            self.assertTrue(op['reason'].endswith(' is outside the crate scope.'), op)

    def test_weight_scopes_follow_the_pinned_evidence(self):
        excluded = {
            op['name'] for op in json.loads((ROOT / 'schema/wallet-coverage.json').read_text())['excluded']
        }
        pinned = {}
        for op in json.loads((ROOT / 'schema/wallet-rest.json').read_text())['operations']:
            weights = [(scope, str(op[key])) for scope, key in (('IP', 'x-ip-weight'), ('UID', 'x-uid-weight')) if key in op]
            self.assertEqual(1, len(weights), op['operationId'])
            if op['operationId'] not in excluded:
                pinned[op['operationId']] = weights[0]
        documented = re.findall(
            r'^\| \[(\w+)\]\(\S+\) \| \w+ \| `\S+` \| (\w+) \| (\d+) \|$',
            (ROOT / 'docs/wallet-coverage.md').read_text(), re.MULTILINE,
        )
        self.assertEqual(pinned, {name: (scope, weight) for name, scope, weight in documented})
        # Generated bindings carry the weight alone; the scope is chosen by this list.
        source = (ROOT / 'src/core_trading/wallet/rate.rs').read_text()
        charged_to_account = re.search(r'let uid = matches!\((.*?)\);', source, re.DOTALL)
        self.assertIsNotNone(charged_to_account)
        self.assertEqual(
            {name for name, (scope, _) in pinned.items() if scope == 'UID'},
            set(re.findall(r'"(\w+)"', charged_to_account[1])),
        )


if __name__ == '__main__':
    unittest.main()
