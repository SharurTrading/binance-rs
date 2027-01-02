# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Every SAPI operation is charged to the counter its pinned schema states."""
import json
from pathlib import Path
import re
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts/codegen'))
import generate  # noqa: E402

OPERATION = re.compile(r': Operation = Operation \{(.*?)\n *\};', re.DOTALL)


def charged(product):
    """The weight and scope that each generated binding carries."""
    source = (generate.product_root(product) / 'rest_requests.rs').read_text()
    found = {}
    for body in OPERATION.findall(source):
        name = re.search(r'name: "(\w+)"', body)[1]
        weight = int(re.search(r'\bweight: ([\d_]+)', body)[1].replace('_', ''))
        scope = re.search(r'scope: WeightScope::(\w+)(?: \{\s*uid: ([\d_]+),?\s*\})?', body)
        found[name] = (weight, scope[1], scope[2] and int(scope[2].replace('_', '')))
    return found


def stated(product):
    facts = json.loads((ROOT / f'schema/{generate.fact_name(product)}-rest.json').read_text())
    found = {}
    for op in facts['operations']:
        if op.get('x-excluded-reason'):
            continue
        ip, uid = op.get('x-ip-weight'), op.get('x-uid-weight')
        if ip is None:
            found[op['operationId']] = (uid, 'Uid', None)
        elif uid is None:
            found[op['operationId']] = (ip, 'Ip', None)
        else:
            found[op['operationId']] = (ip, 'IpAndUid', uid)
    return found


class WeightScopes(unittest.TestCase):
    maxDiff = None

    def test_every_sapi_binding_carries_the_scope_its_schema_states(self):
        for product in sorted(generate.SAPI_PRODUCTS):
            with self.subTest(product=product):
                self.assertEqual(stated(product), charged(product))

    def test_every_product_on_the_sapi_host_is_covered(self):
        on_sapi = set()
        for path in (ROOT / 'schema').glob('*-rest.json'):
            operations = json.loads(path.read_text())['operations']
            if any(op['path'].startswith('/sapi/') for op in operations):
                on_sapi.add(path.name.removesuffix('-rest.json').replace('-', '_'))
        self.assertEqual(on_sapi, generate.SAPI_PRODUCTS)

    def test_a_sapi_operation_without_a_stated_scope_is_refused(self):
        with self.assertRaisesRegex(ValueError, 'anOperation'):
            generate.weight_scope('wallet', {'operationId': 'anOperation', 'x-weight': '1'})

    def test_an_account_weight_outside_sapi_is_refused(self):
        # Those pools count weight by address only, so the account weight would be lost.
        with self.assertRaisesRegex(ValueError, 'anOperation'):
            generate.weight_scope('usdm', {'operationId': 'anOperation', 'x-uid-weight': 5})


if __name__ == '__main__':
    unittest.main()
