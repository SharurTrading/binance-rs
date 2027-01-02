# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Adding an exposed JSON method requires independent response evidence."""
import json
import hashlib
import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
# tests/binary_shapes_contract.rs asks for a message of each field that only the SBE schema states.
SBE = 'https://github.com/binance/binance-spot-api-docs/blob/master/sbe/schemas/'
SPEC = importlib.util.spec_from_file_location('synthesize_binary', ROOT / 'scripts/codegen/synthesize_binary.py')
SYNTHESIZE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SYNTHESIZE)


def named(schema, components, place=''):
    """The place of every field the facts name in a message, such as `.a.P[].ma`."""
    while '$ref' in schema:
        schema = components[schema['$ref'].rsplit('/', 1)[-1]]
    for choice in ('allOf', 'oneOf', 'anyOf'):
        for option in schema.get(choice, []):
            yield from named(option, components, place)
    for name, field in schema.get('properties', {}).items():
        evidence = field.get('x-evidence')
        if not (isinstance(evidence, dict) and evidence['source'].startswith(SBE)):
            yield f'{place}.{name}'
        yield from named(field, components, f'{place}.{name}')
    if isinstance(schema.get('items'), dict):
        yield from named(schema['items'], components, f'{place}[]')


def stated(value, place=''):
    """The place of every field a message states."""
    if isinstance(value, dict):
        for name, member in value.items():
            yield f'{place}.{name}'
            yield from stated(member, f'{place}.{name}')
    elif isinstance(value, list):
        for member in value:
            yield from stated(member, f'{place}[]')


class ResponseShapes(unittest.TestCase):
    maxDiff = None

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
        self.assertEqual(len(corpus['cases']), len({c['id'] for c in corpus['cases']}))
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
        import re
        for path in (ROOT / 'src').glob('*_trading/*/event_payloads.rs'):
            text = path.read_text()
            if 'pub enum UserPayload {' not in text:
                continue
            enum = text.split('pub enum UserPayload {', 1)[1].split('\n}', 1)[0]
            models = ' '.join(case['model'] for case in corpus['cases']
                              if case['product'] == path.parent.name)
            for model in re.findall(r'stream_models::(\w+)', enum):
                self.assertIn(model, models, (path, model))

    def test_every_field_of_a_stream_model_is_stated_by_a_frame(self):
        # stream_shapes_contract.rs fails when a field of a frame has no type. Without a frame
        # that states it, a field could be misspelled in the facts and no test would fail.
        frames = {}
        for case in json.loads((ROOT / 'tests/fixtures/stream-shapes.json').read_text())['cases']:
            message = case['response'][case['unwrap']] if 'unwrap' in case else case['response']
            frames.setdefault((case['product'], case['operation']), set()).update(stated(message))
        missing, checked = [], 0
        for path in (ROOT / 'schema').glob('*-streams.json'):
            product, snapshot = path.stem[:-8].replace('-', '_'), json.loads(path.read_text())
            components = snapshot.get('components', {}).get('schemas', {})
            messages = {name: schema for name, schema in components.items()
                        if 'e' in schema.get('properties', {})}
            for operation in snapshot['operations']:
                [body] = operation['responses']['Raw Stream']['content'].values()
                messages[operation['operationId']] = body['schema']
            for name, schema in messages.items():
                fields = set(named(schema, components))
                checked += len(fields)
                missing += [f'{product} {name} {field}'
                            for field in sorted(fields-frames.get((product, name), set()))]
        self.assertEqual(missing, [])
        self.assertGreater(checked, 1000)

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


if __name__ == '__main__':
    unittest.main()
