# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""A documented price, quantity or rate is an exact field of its reply, not text or a member of `extra`."""
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]

# https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#conditional-fields-in-order-responses
# The table's remaining row, `effectiveSelfTradePreventionMode`, is inside `preventedMatches`.
CONDITIONAL = {
    'icebergQty', 'quoteNotionalLimit', 'preventedMatchId', 'preventedQuantity', 'stopPrice',
    'strategyId', 'strategyType', 'trailingDelta', 'trailingTime', 'usedSor', 'workingFloor',
    'pegPriceType', 'pegOffsetType', 'pegOffsetValue', 'peggedPrice', 'expiryReason'}
# https://github.com/binance/binance-spot-api-docs/blob/master/faqs/quoteNotionalLimit.md
# SOR and the legacy OCO refuse the parameter, and the field appears only when it was sent.
NO_NOTIONAL_LIMIT = {'sorOrder', 'sorOrderPlace', 'orderOco', 'orderListPlace'}

# Members of an official example that no field types, each with the reason.
UNTYPED = {
    # The page says to ignore this field.
    ('portfolio_margin_pro', 'getPortfolioMarginProAccountInfo', 'totalAvailableBalance'),
}
# Names of an amount that are something else in other replies, each with what it is there.
NOT_AMOUNTS = {
    'exchange': 'the name of an exchange',
    'leverage': 'a whole number, where the page documents a JSON integer',
    'limit': 'a count of requests, orders or rows',
    'liquidity': 'MAKER or TAKER',
    'makerCommission': 'whole basis points in the Spot account',
    'takerCommission': 'whole basis points in the Spot account',
    'total': 'a count of rows',
}
# Bodies assembled from a page that lists the fields of two filters as one object.
MERGED = {'json-0760'}


def snapshots():
    """The protocol facts of each product and transport that answers requests."""
    facts = {}
    for path in (ROOT/'schema').glob('*-*.json'):
        product, _, transport = path.stem.rpartition('-')
        if transport in {'rest', 'ws'}:
            facts[product.replace('-', '_'), transport] = json.loads(path.read_text())
    return facts


def replies(facts):
    """Each operation's success body, without the WebSocket envelope."""
    for operation in facts['operations']:
        for status, reply in operation.get('responses', {}).items():
            for content in reply.get('content', {}).values():
                body = content['schema']
                if status == 'Successful Response':
                    envelopes = body.get('oneOf', [body])
                    body = {'oneOf': [envelope.get('properties', {}).get('result', {}) for envelope in envelopes]}
                yield operation['operationId'], body


def objects(schema):
    if isinstance(schema, dict):
        if isinstance(schema.get('properties'), dict):
            yield schema['properties']
        for value in schema.values():
            yield from objects(value)
    elif isinstance(schema, list):
        for value in schema:
            yield from objects(value)


def untyped(schema, value, components):
    """Names of the members of `value` that `schema` does not declare, at every depth."""
    while '$ref' in schema:
        schema = components[schema['$ref'].rsplit('/', 1)[-1]]
    for choice in ('oneOf', 'anyOf'):
        if choice in schema:
            return min((untyped(option, value, components) for option in schema[choice]), key=len)
    if isinstance(value, list):
        return [name for item in value for name in untyped(schema.get('items', {}), item, components)]
    if not isinstance(value, dict):
        return []
    fields, other = schema.get('properties', {}), schema.get('additionalProperties')
    found = []
    for name, member in value.items():
        if name in fields:
            found += untyped(fields[name], member, components)
        elif isinstance(other, dict):
            found += untyped(other, member, components)
        else:
            found.append(name)
    return found


class ReplyAmounts(unittest.TestCase):
    maxDiff = None

    def test_every_spot_order_report_types_the_documented_conditional_fields(self):
        facts, missing, reports = snapshots(), [], 0
        for transport in ('rest', 'ws'):
            for operation, body in replies(facts['spot', transport]):
                for fields in objects(body):
                    if not {'orderId', 'origQty', 'status'} <= set(fields):
                        continue
                    reports += 1
                    expected = set(CONDITIONAL)
                    if operation in NO_NOTIONAL_LIMIT:
                        expected.remove('quoteNotionalLimit')
                    # A placement reply is neither a cancellation nor a query. The WebSocket
                    # list cancellation is documented without the cancelled order's old ID.
                    if operation != 'orderListCancel' and not {'origClientOrderId', 'updateTime'} & set(fields):
                        expected |= {'fills', 'preventedMatches'}
                    missing += [f'{transport} {operation} {name}' for name in sorted(expected-set(fields))]
        self.assertGreater(reports, 30)
        self.assertEqual(missing, [])

    def test_a_name_that_is_an_amount_in_one_reply_is_one_in_every_reply(self):
        # The same name may hold text or an integer only where NOT_AMOUNTS says what it is. The
        # values of the examples are checked by tests/response_shapes_contract.rs.
        amounts, others = set(), {}
        for (product, transport), facts in snapshots().items():
            for operation, body in replies(facts):
                for name, field in (item for fields in objects(body) for item in fields.items()):
                    if 'x-rust-type' in field:
                        continue
                    if field.get('x-decimal') or field.get('type') == 'number':
                        amounts.add(name)
                    elif field.get('type') in {'string', 'integer'}:
                        others.setdefault(name, set()).add(f'{product} {transport} {operation}')
        found = {name: sorted(others[name]) for name in amounts & set(others)}
        self.assertEqual({name: where for name, where in found.items() if name not in NOT_AMOUNTS}, {})
        self.assertEqual(set(found), set(NOT_AMOUNTS))

    def test_every_amount_of_an_official_reply_example_is_typed(self):
        facts = snapshots()
        amounts = {name for snapshot in facts.values() for fields in objects(snapshot['operations'])
                   for name, field in fields.items() if isinstance(field, dict) and field.get('x-decimal')}
        bodies = {key: dict(replies(snapshot)) for key, snapshot in facts.items()}
        found, checked = [], 0
        for case in json.loads((ROOT/'tests/fixtures/response-shapes.json').read_text())['cases']:
            key = case['product'], case['transport']
            body = bodies.get(key, {}).get(case['operation'])
            if body is None or case['id'] in MERGED:
                continue
            checked += 1
            found += [f'{case["id"]} {case["product"]} {case["operation"]} {name}'
                      for name in untyped(body, case['response'], facts[key]['components'].get('schemas', {}))
                      if name in amounts and (case['product'], case['operation'], name) not in UNTYPED]
        self.assertGreater(checked, 900)
        self.assertEqual(found, [])

    def test_an_undeclared_member_is_found_inside_every_kind_of_schema(self):
        report = {'type': 'object', 'properties': {'price': {'type': 'string'}}}
        schema = {'type': 'object', 'properties': {
            'rows': {'type': 'array', 'items': {'$ref': '#/components/schemas/Report'}},
            'keyed': {'type': 'object', 'additionalProperties': report},
            'either': {'oneOf': [{'type': 'object', 'properties': {}}, report]}}}
        row = {'price': '1', 'stopPrice': '2'}
        for value in ({'rows': [row]}, {'keyed': {'BTCUSDT': row}}, {'either': row}):
            self.assertEqual(untyped(schema, value, {'Report': report}), ['stopPrice'])


if __name__ == '__main__':
    unittest.main()
