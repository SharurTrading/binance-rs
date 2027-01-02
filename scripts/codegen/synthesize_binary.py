# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0
"""Synthesize the binary corpus wire bytes from the pinned official SBE schemas.

Usage: python3 scripts/codegen/synthesize_binary.py [--check]
Every SBE case of tests/fixtures/binary-shapes.json gets its bytes from the schema
snapshots in schema/spot/ alone: no Rust decoder, native model or network is involved.
`newer_hex` holds the same message in the next version of its schema, with fields the pinned
version does not know appended to the block of every message and group entry.
The case list, native associations and expected values stay as authored in the corpus.
The ASCII FIX cases have no SBE template and are left as they are.
"""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import sys

ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT/'tests/fixtures/binary-shapes.json'
TIME = 1_700_000_000_000_000
WIDTHS = {'char':1,'int8':1,'uint8':1,'int16':2,'uint16':2,'int32':4,'uint32':4,
          'float':4,'int64':8,'uint64':8}
# The message each length-prefixed message field carries, one per entry of its group.
NESTED = {
    'ExchangeInfoResponse.exchangeFilters.filter':15, 'ExchangeInfoResponse.symbols.filters.filter':1,
    'ExecutionRulesResponse.symbolRules.rules.rule':22,
    'MyFiltersResponse.exchangeFilters.filter':15, 'MyFiltersResponse.symbolFilters.filter':1,
    'MyFiltersResponse.assetFilters.filter':21,
    'WebSocketResponse.result':101, 'ErrorResponse.data':307,
    'CancelOpenOrdersResponse.responses.response':305,
    'CancelReplaceOrderResponse.cancelResponse':305, 'CancelReplaceOrderResponse.newOrderResponse':300,
}
# Field bytes a later schema version appends to a block: no plausible length or count.
ADDED = bytes.fromhex('a55a01')
ASSETS = {'asset','baseAsset','quoteAsset','commissionAsset','discountAsset','Currency','MiscFeeCurr'}


class Schema:
    """One pinned schema snapshot, or its next version, and its message writer."""
    def __init__(self, snapshot, framed, newer=False):
        root = snapshot['schema']
        self.framed = framed
        self.added = ADDED if newer else b''
        self.id, self.version = int(root['id']), int(root['version'])+newer
        self.types = {t['name']:t for n in root['children'] if n['kind'] == 'types' for t in n['children']}
        self.messages = {int(n['id']):n for n in root['children'] if n['kind'] == 'message'}

    def encoding(self, name):
        """Primitive type and byte width of a scalar type."""
        node = self.types.get(name)
        if node is None:
            return name, WIDTHS[name]
        if node['kind'] in {'enum','set'}:
            return self.encoding(node['encodingType'])
        width = WIDTHS[node['primitiveType']]*int(node.get('length', 1))
        return ('int128' if name == 'mantissa128' else node['primitiveType']), width

    def scalar(self, field, populated, overrides):
        name, kind = field['name'], self.types.get(field['type'], {}).get('kind')
        primitive, width = self.encoding(field['type'])
        optional = field.get('presence') == 'optional'
        if name in overrides:
            value = overrides[name]
        elif optional and not populated:
            value = None
        elif primitive == 'float':
            value = 1.25
        elif kind == 'enum':
            value = self.types[field['type']]['children'][0]['value']
            value = ord(value) if primitive == 'char' else int(value)
        elif kind == 'set':
            value = 0
        elif field['type'] == 'exponent8':
            value = -2
        elif field['type'] == 'utcTimestampUs' and name.endswith('Time'):
            value = TIME
        elif name == 'status' and field['type'] == 'uint16':
            value = 200
        else:
            value = 1
        if value is None:
            if not optional:
                raise ValueError(('null for a required field', name))
            if primitive == 'float':
                return bytes.fromhex('0000c07f')
            if primitive == 'char':
                return bytes(width)
            return (bytes(width-1)+b'\x80') if primitive.startswith('int') else b'\xff'*width
        if primitive == 'float':
            return struct.pack('<f', value)
        return value.to_bytes(width, 'little', signed=primitive.startswith('int'))

    def data(self, field, path, populated, overrides):
        name, kind = field['name'], field['type']
        if name in overrides:
            value = overrides[name]
        elif not populated and kind.startswith('optional'):
            value = b''
        elif 'messagedata' in kind.lower():
            value = self.message(NESTED[path], True)
        elif name.lower().endswith('symbol'):
            value = b'BTCUSDT'
        elif name in ASSETS:
            value = b'BTC'
        else:
            value = b'NONE' if name == 'rejectReason' else b'audit-1'
        length = WIDTHS[self.types[kind]['children'][0]['primitiveType']]
        return len(value).to_bytes(length, 'little')+value

    def block(self, nodes):
        return len(self.added)+sum(self.encoding(n['type'])[1] for n in nodes
                                   if n['kind'] == 'field' and n.get('presence') != 'constant')

    def body(self, nodes, path, populated, overrides):
        # Fields, then groups, then variable data, each in schema order.
        wire = b''
        for node in nodes:
            if node['kind'] == 'field' and node.get('presence') != 'constant':
                wire += self.scalar(node, populated, overrides)
        wire += self.added
        for node in nodes:
            local = f"{path}.{node['name']}"
            if node['kind'] == 'field':
                continue
            if node['kind'] == 'data':
                wire += self.data(node, local, populated, overrides)
            else:
                children = node.get('children', [])
                entries = overrides.get(node['name'], [{}] if populated else [])
                for part in self.types[node.get('dimensionType', 'groupSizeEncoding')]['children']:
                    value = {'blockLength':self.block(children), 'numInGroup':len(entries)}[part['name']]
                    wire += value.to_bytes(WIDTHS[part['primitiveType']], 'little')
                for entry in entries:
                    wire += self.body(children, local, populated, entry)
        return wire

    def message(self, template, populated, overrides=None):
        """One complete message; `overrides` replace values by schema field name."""
        node = self.messages[template]
        nodes = node.get('children', [])
        wire = struct.pack('<4H', self.block(nodes), template, self.id, self.version)
        if self.framed:
            wire += struct.pack('<Iq', 1, TIME)
        wire += self.body(nodes, node['name'], populated, overrides or {})
        return struct.pack('<IH', len(wire)+6, 0xeb50)+wire if self.framed else wire


def targeted(api, fix):
    """Named cases whose combination of legs or values the two plain forms cannot show."""
    def refusal(code, data=b''):
        return api.message(100, False, {'code':code, 'msg':b'synthetic rejection', 'data':data})
    receipt = api.message(305, True)
    mixed = api.message(307, True, {'newOrderResult':1, 'newOrderResponse':refusal(-2010)})
    refused = api.message(307, True, {'cancelResult':1, 'newOrderResult':2,
                                      'cancelResponse':refusal(-2011), 'newOrderResponse':b''})
    partial = refusal(-2021, mixed)
    return {
        'api_307_cancel_success_new_failure':mixed,
        'api_100_partial_outer_error':partial,
        'api_307_cancel_failure_new_notattempted':refused,
        'api_100_cancel_failure_outer_error':refusal(-2022, refused),
        # The short acknowledgement is the plain form; these legs hold a whole new order.
        'api_307_cancel_success_new_full':api.message(307, True, {'newOrderResponse':api.message(302, True)}),
        'api_307_cancel_failure_new_result':api.message(307, True, {
            'cancelResult':1, 'cancelResponse':refusal(-2011), 'newOrderResponse':api.message(301, True)}),
        'api_50_ws_partial_error':api.message(50, False, {'status':409, 'result':partial}),
        'api_306_mixed_cancel_receipts':api.message(306, True, {
            'responses':[{'response':receipt}, {'response':api.message(312, True)}]}),
        'api_601_null_clear_time_valid_subscription':api.message(601, True, {'clearTime':None}),
        # A BUY order that spent its quote notional limit, one prevented match on the way.
        'api_302_quote_notional_limit_reached':api.message(302, True, {
            'priceExponent':-8, 'quoteNotionalLimit':9_000_000_001, 'status':6, 'expiryReason':10,
            'selfTradePreventionMode':6,
            'preventedMatches':[{'price':250, 'effectiveSelfTradePreventionMode':5}]}),
        'api_603_exhausted_with_applied_prevention_mode':api.message(603, True, {
            'priceExponent':-8, 'quoteNotionalLimit':9_000_000_001, 'orderStatus':6, 'executionType':5,
            'expiryReason':9, 'selfTradePreventionMode':6, 'effectiveSelfTradePreventionMode':5}),
        'api_103_quote_notional_limit_flags':api.message(103, True, {
            'symbols':[{'status':4, 'opoAllowed':1, 'marketQuoteNotionalLimitAllowed':1,
                        'limitQuoteNotionalLimitAllowed':0}]}),
        'api_610_stated_shutdown_time':api.message(610, True, {'shutdownTime':TIME+600_000_000}),
        'fix_98_quote_notional_limit_reached':fix.message(98, True, {
            'PriceExponent':-8, 'QuoteNotionalLimit':9_000_000_001, 'ExpiryReason':10,
            'EffectiveSelfTradePreventionMode':ord('5')}),
    }


def writers(snapshots, newer=False):
    """One message writer for each pinned schema, or for its next version."""
    return {source:Schema(snapshots[source], source == 'fix-sbe', newer)
            for source in ('api-sbe','fix-sbe','market-sbe')}


def synthesize(corpus, snapshots):
    """Fill every SBE case and the source provenance from the pinned snapshots."""
    schemas, later = writers(snapshots), writers(snapshots, True)
    named = targeted(schemas['api-sbe'], schemas['fix-sbe'])
    newer = targeted(later['api-sbe'], later['fix-sbe'])
    for source in corpus['sources']:
        if source['id'] in schemas:
            source['url'] = snapshots[source['id']]['source']
            source['sha256'] = snapshots[source['id']]['sha256']
    for case in corpus['cases']:
        schema = schemas.get(case['source'])
        if schema is None:
            continue
        if case['mode'] == 'targeted':
            wire, added = named.pop(case['id']), newer[case['id']]
        else:
            wire, added = (writer.message(case['template_id'], case['mode'] == 'populated')
                           for writer in (schema, later[case['source']]))
            case['name'] = schema.messages[case['template_id']]['name']
        case['length'] = len(wire)
        case['hex'] = wire.hex()
        case['newer_hex'] = added.hex()
        case['wire_sha256'] = hashlib.sha256(wire).hexdigest()
    if named:
        raise ValueError(('targeted recipe without a corpus case', sorted(named)))
    return corpus


def render():
    """Current corpus text and the text the pinned schemas give."""
    current = CORPUS.read_text()
    corpus = json.loads(current)
    snapshots = {source['id']:json.loads((ROOT/source['snapshot']).read_text())
                 for source in corpus['sources'] if 'snapshot' in source}
    return current, json.dumps(synthesize(corpus, snapshots), indent=2)+'\n'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true', help='report drift without writing')
    current, wanted = render()
    if parser.parse_args().check:
        if current != wanted:
            sys.exit('binary corpus differs from the pinned schemas; run scripts/codegen/synthesize_binary.py')
    else:
        CORPUS.write_text(wanted)


if __name__ == '__main__':
    main()
