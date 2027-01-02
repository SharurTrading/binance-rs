# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Adding an exposed JSON method requires independent response evidence."""
from collections import Counter
import hashlib
import importlib.util
import json
from pathlib import Path
import re
from types import SimpleNamespace
import unittest

ROOT = Path(__file__).resolve().parents[2]
# The products whose name in the audit differs from their name here.
PRODUCTS = {'USDⓈ-M': 'usdm', 'COIN-M': 'coinm', 'Algo Trading': 'algo', 'Alpha Trading': 'alpha',
            'Stocks Trading': 'stocks'}


def script(name):
    """A module of scripts/codegen, which is no package."""
    spec = importlib.util.spec_from_file_location(name, ROOT / f'scripts/codegen/{name}.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


SYNTHESIZE, SHAPES = script('synthesize_binary'), script('response_shapes')


class ResponseShapes(unittest.TestCase):
    def test_every_executable_method_has_response_evidence(self):
        corpus = json.loads((ROOT / 'tests/fixtures/response-shapes.json').read_text())
        expected = set()
        for path in (ROOT / 'schema').glob('*.json'):
            product, _, transport = path.stem.rpartition('-')
            if transport not in {'rest', 'ws'}:
                continue
            snapshot = json.loads(path.read_text())
            for operation in snapshot['operations']:
                if operation.get('x-excluded-reason'):
                    continue
                expected.add((product.replace('-', '_'), transport, operation['operationId']))
        for product in ('spot', 'usdm', 'coinm'):
            for operation in ('session.logon', 'session.status', 'session.logout'):
                expected.add((product, 'session', operation))
        expected.add(('margin', 'ws', 'userDataStream.subscribe.listenToken'))
        actual = {(op['product'], op['transport'], op['operation'])
                  for op in corpus['operations']}
        self.assertEqual(expected, actual)
        cases = {(case['product'], case['transport'], case['operation'])
                 for case in corpus['cases']}
        self.assertEqual(actual, cases)
        self.assertTrue(all(c['source'].startswith('https://') for c in corpus['cases']))

    def test_every_stream_route_and_private_dto_has_evidence(self):
        corpus = json.loads((ROOT / 'tests/fixtures/stream-shapes.json').read_text())
        actual = {(case['product'], case['operation']) for case in corpus['cases']}
        for path in (ROOT / 'schema').glob('*-streams.json'):
            product = path.stem[:-8].replace('-', '_')
            snapshot = json.loads(path.read_text())
            expected = {(product, op['operationId']) for op in snapshot['operations']}
            self.assertFalse(expected - actual)
        # Public user-event alternatives are another inventory, outside route snapshots.
        for path in (ROOT / 'src').glob('*_trading/*/event_payloads.rs'):
            text = path.read_text()
            if 'pub enum UserPayload {' not in text:
                continue
            enum = text.split('pub enum UserPayload {', 1)[1].split('\n}', 1)[0]
            models = ' '.join(case['model'] for case in corpus['cases']
                              if case['product'] == path.parent.name)
            for model in re.findall(r'stream_models::(\w+)', enum):
                self.assertIn(model, models, (path, model))

    def test_every_field_of_a_reply_model_without_facts_is_stated(self):
        # binary_shapes_contract.rs asks for a message of every field that the facts name. The session
        # replies and the listen-token subscription have no facts, so their models are read instead.
        corpus = json.loads((ROOT / 'tests/fixtures/response-shapes.json').read_text())
        models = {(op['product'], op['transport'], op['operation']): op['model'] for op in corpus['operations']
                  if not re.search('::(rest|ws)_models::', op['model'])}
        replies = {}
        for case in corpus['cases']:
            if model := models.get((case['product'], case['transport'], case['operation'])):
                replies.setdefault((case['product'], model.rpartition('::')[2]), []).append(case['response'])
        self.assertEqual(set(replies), {('spot', 'SessionStatus'), ('usdm', 'SessionStatus'),
                                        ('coinm', 'SessionStatus'), ('margin', 'Subscription')})
        structures = SHAPES.UnreadModels(SimpleNamespace(ROOT=ROOT)).defs.items()
        missing = []
        for (product, name), stated in replies.items():
            [(kind, fields, _)] = [model for path, model in structures
                                   if f'::{product}::' in path and path.endswith(f'::{name}')]
            self.assertEqual(kind, 'struct')
            for field, key, typ in fields:
                # A field that is a model of its own would need its fields read too.
                self.assertIn(re.sub('.*(::|<)', '', typ).strip('>'), SHAPES.LEAVES | {'UnknownMessage'})
                if field != 'extra' and all(reply.get(key) in (None, '', []) for reply in stated):
                    missing.append(f'{product} {name} .{key}')
        self.assertEqual(missing, [])

    def test_every_pinned_binary_definition_has_wire_evidence(self):
        corpus = json.loads((ROOT / 'tests/fixtures/binary-shapes.json').read_text())
        for source in corpus['sources']:
            if 'snapshot' not in source:
                continue
            snapshot = json.loads((ROOT / source['snapshot']).read_text())
            self.assertEqual(snapshot['sha256'], source['sha256'])
            nodes = snapshot['schema']['children']
            if source['protocol'] in {'oe', 'md'}:
                messages = next(n for n in nodes if n['kind'] == 'messages')['children']
                expected = {n['msgtype'] for n in messages}
                actual = {c['message_type'] for c in corpus['cases']
                          if c['source'] == source['id']}
            else:
                expected = {int(n['id']) for n in nodes if n['kind'] == 'message'}
                actual = {c['template_id'] for c in corpus['cases']
                          if c['source'] == source['id']}
            self.assertEqual(expected, actual)
        for case in corpus['cases']:
            wire = bytes.fromhex(case['hex'])
            self.assertEqual(len(wire), case['length'])
            self.assertEqual(hashlib.sha256(wire).hexdigest(), case['wire_sha256'])

    def test_binary_corpus_is_what_the_pinned_schemas_synthesize(self):
        current, wanted = SYNTHESIZE.render()
        self.assertTrue(current == wanted, 'run scripts/codegen/synthesize_binary.py')

    def test_fixture_ids_are_unique_and_the_audit_states_the_totals(self):
        replies, events, binary = (json.loads((ROOT / f'tests/fixtures/{name}-shapes.json').read_text())
                                   for name in ('response', 'stream', 'binary'))
        for corpus in (replies, events, binary):
            ids = Counter(case['id'] for case in corpus['cases'])
            self.assertEqual([name for name, count in ids.items() if count > 1], [])
        templates = Counter(source for source, _ in {
            (case['source'], case.get('template_id', case.get('message_type'))) for case in binary['cases']})
        checks = [(case['source'], case.get('template_id'), check['model'])
                  for case in binary['cases'] for check in case['native_checks']]
        methods = Counter((op['product'], op['transport']) for op in replies['operations'])
        rest = sum(count for (_, transport), count in methods.items() if transport == 'rest')
        sessions = sum(count for (_, transport), count in methods.items() if transport == 'session')
        # Margin's listen-token subscription is the one WebSocket method that no catalog has.
        catalog = len(replies['operations'])-rest-sessions-1
        audit = (ROOT / 'docs/response-shape-audit.md').read_text()
        prose = ' '.join(audit.split())
        totals = (
            f'**{len(replies["operations"])} methods**: {rest} REST, {catalog} catalog WebSocket methods, '
            f'{sessions} manual session methods and Margin\'s manual listen-token subscription',
            f'**{len(replies["cases"])} JSON method cases**',
            f'**{len(events["cases"])} stream cases covering {len(events["operations"])} routes/event kinds**',
            f'**{len(binary["cases"])} binary cases**',
            f'all {templates["api-sbe"]} API SBE, {templates["fix-sbe"]} FIX SBE and {templates["market-sbe"]} market '
            f'SBE templates, plus all {templates["fix-oe"]} order-entry and {templates["fix-md"]} market-data',
            f'There are {len(checks)} native decoding checks across {len(set(checks))} template/model associations '
            f'and {sum(len(case["assertions"]) for case in binary["cases"])} explicit projection assertions')
        self.assertEqual([total for total in totals if total not in prose], [])
        self.assertEqual({name: total for name, total in binary['coverage'].items() if name != 'notes'}, {
            'wire_cases': len(binary['cases']),
            'api_templates': templates['api-sbe'],
            'fix_sbe_templates': templates['fix-sbe'],
            'market_sbe_templates': templates['market-sbe'],
            'ascii_order_entry_definitions': templates['fix-oe'],
            'ascii_market_data_definitions': templates['fix-md'],
            'native_mapped_templates': len({(source, template) for source, template, _ in checks}),
            'native_template_model_associations': len(set(checks)),
        })
        rows = {}
        for name, *counts in re.findall(r'^\| (.+?) \| (\d+) \| (\d+) \| (\d+)', audit, re.M):
            product = PRODUCTS.get(name, name.lower().replace(' ', '_'))
            rows[product] = [int(count) for count in counts]
        self.assertEqual(rows, {product: [
            methods[product, 'rest'],
            methods[product, 'ws']-(product == 'margin'),
            methods[product, 'session']+(product == 'margin'),
        ] for product, _ in methods})


if __name__ == '__main__':
    unittest.main()
