# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Structural fixture assertions must retain nested unknown-evidence detection."""
from contextlib import redirect_stdout
import importlib.util
from io import StringIO
from pathlib import Path
import re
import shutil
import tempfile
import sys
from types import SimpleNamespace
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('response_shapes', ROOT/'scripts/codegen/response_shapes.py')
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


def load_map_response_enums():
    spec = importlib.util.spec_from_file_location('map_response_enums', ROOT/'scripts/codegen/map_response_enums.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def load_generate():
    sys.path.insert(0, str(ROOT/'scripts/codegen'))
    try:
        import generate
    finally:
        sys.path.pop(0)
    return generate


def shared_filter(setter_doc, field_type='string'):
    return {'type': 'object', 'x-rust-type-name': 'SharedFilterInput', 'x-setter-doc': setter_doc,
            'x-evidence': [{'source': setter_doc}],
            'properties': {'side': {'type': field_type, 'description': setter_doc}}}


class CodegenEvidence(unittest.TestCase):
    def test_enum_mapping_reproduces_the_committed_facts(self):
        mapping = load_map_response_enums()
        with tempfile.TemporaryDirectory() as directory:
            mapping.ROOT = Path(directory)
            shutil.copytree(ROOT/'schema', mapping.ROOT/'schema')
            with redirect_stdout(StringIO()):
                for product in ['usdm', 'coinm', 'spot', 'wallet', 'convert']:
                    for kind in ['rest', 'ws', 'streams']:
                        mapping.apply(product, kind)
            stale = [path.name for path in sorted((ROOT/'schema').glob('*.json'))
                     if path.read_bytes() != (mapping.ROOT/'schema'/path.name).read_bytes()]
        self.assertEqual(stale, [])

    def test_futures_enum_facts_cite_only_their_own_market(self):
        mapping = load_map_response_enums()
        for product, other_market in {'usdm': 'derivatives-trading-coin', 'coinm': 'derivatives-trading-usd'}.items():
            for name, fact in mapping.facts(product).items():
                cited = [*fact['x-sources'], fact.get('x-evidence', {}).get('source', '')]
                self.assertEqual([page for page in cited if other_market in page], [], f'{product} {name}')

    def test_generated_enum_docs_list_the_page_behind_extra_evidence(self):
        # The generated docs say every variant is documented at an `x-sources` page.
        mapping = load_map_response_enums()
        for product in ['usdm', 'coinm']:
            fact = mapping.facts(product)['TimeInForce']
            self.assertIn('GTE_GTC', fact['enum'])
            self.assertIn(fact['x-evidence']['source'], fact['x-sources'], product)

    def open_enum_docs(self, evidence):
        generate = load_generate()
        generate.OPEN_ENUMS.clear()
        self.addCleanup(generate.OPEN_ENUMS.clear)
        fact = {'type': 'string', 'enum': ['LISTED', 'SEEN'], 'description': 'Summary.',
                'x-sources': ['https://example.test/listed'], 'x-evidence': evidence}
        generate.Models({'Kind': fact}).open_enum({'$ref': '#/components/schemas/Kind'})
        return generate.render_open_enum('Kind', *generate.OPEN_ENUMS['Kind'])

    def test_generated_enum_docs_separate_values_their_sources_do_not_list(self):
        rendered = self.open_enum_docs([{'values': ['SEEN'], 'reason': 'on no page; recorded once.'}])
        self.assertIn('/// - <https://example.test/listed>\n///\n/// Also named, though not listed there:\n///\n'
                      '/// - `SEEN`: on no page; recorded once.\n///\n', rendered)
        self.assertNotIn('not documented there', rendered)
        # A named value the sources omit does not decode to `Unknown`, so neither text may say it does.
        self.assertIn('    /// Any other value, kept exactly as the venue sent it.\n    Unknown(String),', rendered)
        self.assertNotIn('the source documentation does not list', rendered)
        sourced = self.open_enum_docs([])
        self.assertNotIn('not listed there', sourced)
        self.assertIn('    /// A value the source documentation does not list, kept exactly as the venue sent it.\n'
                      '    Unknown(String),', sourced)

    def test_enum_evidence_for_a_value_the_enum_does_not_name_is_refused(self):
        with self.assertRaisesRegex(ValueError, 'evidence for a value the enum does not name'):
            self.open_enum_docs([{'values': ['ABSENT'], 'reason': 'recorded once.'}])

    def test_an_optional_stream_parameter_leaves_the_name_with_its_suffix(self):
        generate = load_generate()
        speed = {'name': 'updateSpeed', 'schema': {'type': 'string', 'enum': ['1s']}, 'x-default-speed': '3s'}
        name, code, docs = generate.optional_suffix('{symbol}@markPrice@{updateSpeed}', speed)
        self.assertEqual(name, '{symbol}@markPrice')
        self.assertIn("name.push('@');", code)
        self.assertIn('default of 3s', docs)
        with self.assertRaisesRegex(ValueError, 'without its default'):
            generate.optional_suffix('{symbol}@markPrice@{updateSpeed}', {**speed, 'x-default-speed': None})
        with self.assertRaisesRegex(ValueError, 'at the end of the name'):
            generate.optional_suffix('{symbol}@{updateSpeed}@markPrice', speed)

    def test_provider_description_formats_identifiers_without_changing_markdown(self):
        generate = load_generate()
        text = 'BNBBurn, marginLevel and MARGIN_CALL; `orderId` [wire](https://example.test/orderId).'
        rendered = generate.description_docs(text)
        self.assertEqual(rendered, '`BNBBurn`, `marginLevel` and `MARGIN_CALL`; `orderId` [wire](https://example.test/orderId).')

    def test_setter_doc_replaces_stock_setter_line_and_keeps_wire_key(self):
        generate = load_generate()
        rendered = generate.setter_summary('filter', {'x-setter-doc': 'Matches executionReport only.'}, 'optional')
        self.assertEqual(rendered, 'Matches `executionReport` only.\n    /// Wire key: `filter`; optional.')
        stock = generate.setter_summary('filter', {}, 'required')
        self.assertEqual(stock, 'Set the provider `filter` parameter (required).')

    def test_shared_request_type_name_ignores_documentation_differences(self):
        generate = load_generate()
        models = generate.Models({})
        first = models.type(shared_filter('First caveat.'), 'FirstFilter', response=False)
        second = models.type(shared_filter('Second caveat.'), 'SecondFilter', response=False)
        self.assertEqual((first, second), ('SharedFilterInput', 'SharedFilterInput'))

    def test_shared_request_type_name_with_different_properties_is_refused(self):
        generate = load_generate()
        models = generate.Models({})
        models.type(shared_filter('Caveat.'), 'FirstFilter', response=False)
        with self.assertRaisesRegex(ValueError, 'shared request type name with different properties'):
            models.type(shared_filter('Caveat.', field_type='integer'), 'SecondFilter', response=False)

    def test_a_row_the_generator_cannot_type_exactly_is_refused(self):
        models = load_generate().Models({})
        text, decimal = {'type': 'string'}, {'type': 'string', 'x-decimal': True}
        rows = {'type': 'array', 'items': {'type': 'array', 'x-prefixItems': [decimal, decimal]}}
        self.assertEqual(models.type(rows, 'Bids'), 'Vec<PriceLevel>')
        for columns in ([text, decimal], [decimal], [decimal]*3):
            rows['items']['x-prefixItems'] = columns
            with self.assertRaisesRegex(ValueError, 'row without an exact wire type'):
                models.type(rows, 'Bids')
        rows['items'] = {'type': 'array', 'items': decimal}
        with self.assertRaisesRegex(ValueError, 'row of decimals without its columns'):
            models.type(rows, 'Bids')

    def test_no_declared_field_is_raw_json(self):
        # Declared fields only. `extra` holds every member the schema does not declare, documented
        # or not; test_reply_amounts.py checks that no documented reply amount is one of them.
        field = re.compile(r'^    pub (?!extra:)(\w+):(.*?),$', re.MULTILINE | re.DOTALL)
        raw = [f'{path.relative_to(ROOT)} {name}'
               for path in sorted((ROOT/'src').glob('**/*_models.rs'))
               for name, rust_type in field.findall(path.read_text())
               if re.search(r'\bValue\b', rust_type)]
        self.assertEqual(raw, [])

    def test_repeated_aliases_and_multiline_nested_types_keep_unknown_checks(self):
        source = '''pub enum Member {
    Known(String),
    Unknown(super::event_payloads::UnknownMessage),
}
pub type Receipt = Member;
pub struct Response {
    pub nested: Option<
        Vec<Receipt>
    >,
}
pub enum Stream {
    Rows(
        Box<Response>,
    ),
    Unknown(super::event_payloads::UnknownMessage),
}
'''
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'src').mkdir()
            (root/'src/models.rs').write_text(source)
            checks = MODULE.EvidenceChecks(SimpleNamespace(ROOT=root))
            first = checks.predicate('binance_client::models::Receipt')
            second = checks.predicate('binance_client::models::Receipt')
            self.assertEqual(first, second)
            self.assertNotEqual(first, '|_|false')
            self.assertNotEqual(checks.predicate('binance_client::models::Response'), '|_|false')
            self.assertNotEqual(checks.predicate('binance_client::models::Stream'), '|_|false')
            code = checks.code()
            self.assertIn('.iter().any(', code)
            self.assertIn('.as_ref().is_some_and(', code)
            self.assertIn('binance_client::models::Stream::Rows(item)', code)
            self.assertIn('binance_client::models::Member::Unknown(_)', code)

    def predicate(self, source, typ):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root/'src').mkdir()
            (root/'src/models.rs').write_text(source)
            return MODULE.EvidenceChecks(SimpleNamespace(ROOT=root)).predicate('binance_client::models::'+typ)

    def test_a_type_that_cannot_be_found_is_refused(self):
        source = '''pub struct Response {
    pub rows: Vec<Imported>,
}
'''
        with self.assertRaisesRegex(ValueError, 'cannot find.*Imported'):
            self.predicate(source, 'Response')

    def test_an_alias_broken_over_two_lines_and_map_values_are_checked(self):
        source = '''pub enum Member {
    Known(String),
    Unknown(super::event_payloads::UnknownMessage),
}
pub type Rows =
    Vec<Member>;
pub struct Keyed {
    pub optional: Option<
        BTreeMap<
            String,
            Member,
        >,
    >,
    pub count: i64,
}
'''
        self.assertIn('.iter().any(', self.predicate(source, 'Rows'))
        self.assertNotEqual(self.predicate(source, 'Keyed'), '|_|false')


if __name__ == '__main__':
    unittest.main()
