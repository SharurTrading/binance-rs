# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Offline dispatch and completeness ledger for independently sourced wire fixtures."""
import json
import subprocess
import re


# Types that read a whole value: numbers, texts, validated identities, and rows, where the
# only columns kept as sent are those the documentation says to ignore.
LEAVES = {'String', 'bool', 'i64', 'u64', 'Decimal', 'WideDecimal', 'Symbol', 'SensitiveString', 'Asset',
          'PriceLevel', 'Kline', 'PriceKline', 'AssetInventory', 'ClientOrderId', 'ClientAlgoId', 'OrderId', 'OrderListId', 'TradeId',
          'RecordId', 'TransactionId', 'PreventedMatchId', 'QuoteId', 'AcceptanceOrderId', 'WithdrawalId',
          'Network', 'BlockTradeSettlementKey', 'AccountEmail', 'TokenContract'}
# Types that tests/support/unread.rs checks by hand.
CHECKED = {'UnknownMessage', 'StatedIdentity', 'MarginAsset', 'BatchResult', 'Subscription',
           'UnreadableIsolatedAccount'}


class UnreadModels:
    """List the members that can keep something unread, for each Rust model that a fixture decodes to."""
    def __init__(self, g):
        self.g = g
        self.defs = {}
        self.lines = {}
        for path in (g.ROOT/'src').rglob('*.rs'):
            scope = 'binance_client::'+'::'.join(path.relative_to(g.ROOT/'src').with_suffix('').parts)
            source = path.read_text()
            for match in re.finditer(r'pub (struct|enum) (\w+)(?:<[^\n]+>)? \{\n(.*?)^\}', source, re.M|re.S):
                kind, name, body = match.groups()
                self.defs[scope+'::'+name] = (kind, self.members(kind, body), scope)
            for name, typ in re.findall(r'^pub type (\w+) =\s*([^;]+);$', source, re.M):
                self.defs[scope+'::'+name] = ('alias', ' '.join(typ.split()), scope)

    @staticmethod
    def members(kind, body):
        """The name, wire key and type of each field, or the name and type of each alternative."""
        if kind == 'enum':
            return [(name, None, ' '.join(inner.split()).removesuffix(','))
                    for name, inner in re.findall(r'^    (\w+)(?:\((.*?)\))?,$', body, re.M|re.S)]
        members, start = [], 0
        for match in re.finditer(r'^    pub (\w+):\s(.*?),$(?=\n {4}[^\s>]|\n?\Z)', body, re.M|re.S):
            key = re.search(r'\brename = "([^"]+)"', body[start:match.start()])
            members.append((match[1], key[1] if key else match[1], ' '.join(match[2].split())))
            start = match.end()
        return members

    @staticmethod
    def absolute(typ, scope):
        typ = typ.replace('crate::', 'binance_client::')
        for product in ['spot','usdm','coinm','options','margin','wallet','convert','sub_account']:
            typ = typ.replace('binance_client::'+product+'::', 'binance_client::core_trading::'+product+'::')
        while typ.startswith('super::'):
            scope = scope.rsplit('::', 1)[0]
            typ = typ.removeprefix('super::')
        if not typ.startswith('binance_client::'):
            typ = scope+'::'+typ
        return typ

    def holds(self, typ, scope=''):
        """Whether a decoded `typ` can keep something unread. Lists each model it reaches."""
        # Undo rustfmt's line breaks inside a long generic type.
        typ = re.sub(r',?\s*>', '>', re.sub(r'<\s+', '<', typ.strip()))
        outer, _, inner = typ.partition('<')
        name = outer.rsplit('::', 1)[-1]
        if typ.startswith('['):
            return self.holds(typ[1:].rsplit(';', 1)[0], scope)
        if name in {'Vec', 'Option', 'Box', 'BTreeMap', 'BatchResult'}:
            value = inner[:-1].split(',', 1)[1] if name == 'BTreeMap' else inner[:-1]
            return self.holds(value, scope)
        if name in CHECKED: return True
        typ = self.absolute(typ, scope)
        if typ in self.lines: return self.lines[typ] != ''
        if typ not in self.defs:
            if name in LEAVES: return False
            raise ValueError(('response type the shape check cannot find', typ))
        kind, members, local = self.defs[typ]
        if kind == 'alias': return self.holds(members, local)
        if name in LEAVES: return False
        # A model can hold itself, so it is listed before its members are read.
        self.lines[typ] = None
        if kind == 'struct':
            # Without a map of unknown fields serde would drop them, and no check could see it.
            if not any(field == 'extra' for field, _, _ in members):
                raise ValueError(('response model drops the fields it does not know', typ))
            held = [f'{field} {self.g.lit(key)}' for field, key, inner in members if field != 'extra' and self.holds(inner, local)]
        else:
            held = [name for name, _, inner in members if inner and self.holds(inner, local)]
            if not held:
                # Each alternative is one value of a field, such as an order side.
                self.lines[typ] = ''
                return False
            if len(held) != len(members):
                raise ValueError(('response alternative that keeps nothing unread', typ))
        self.lines[typ] = f'{typ} {{{" ".join(held)}}}'
        return True

    def write(self):
        code = '''//! Each model that a documented message decodes to, and its members that can keep something
//! unread. A structure without a map of unknown fields does not compile here.
use super::{Unread,enumerations,fields,structures};
'''
        for macro, kind in [('structures', 'struct'), ('enumerations', 'enum')]:
            lines = sorted(line for typ, line in self.lines.items() if line and self.defs[typ][0] == kind)
            code += f'\n{macro}! {{\n'+'\n'.join('    '+line for line in lines)+'\n}\n'
        path = self.g.ROOT/'tests/support/unread_models.rs'
        self.g.write(path, self.g.HEADER+code)
        subprocess.run(['rustfmt','--edition','2024',str(path)],check=True)


# The test that includes a dispatch says what `typed` checks of a message and its model.
IMPORTS = 'use super::{Checked,typed};\nuse serde_json::Value;\n'


def model_dispatch(g, unread, name, summary, models):
    """Write tests/support/{name}.rs, which checks a value as the Rust model a fixture names."""
    code = f'//! {summary}\n{IMPORTS}pub(super) fn check(model:&str,value:Value)->Checked{{check_0(model,value)}}\n'
    models = sorted(models)
    chunks = [models[i:i+8] for i in range(0,len(models),8)]
    for i, chunk in enumerate(chunks):
        code += f'fn check_{i}(model:&str,value:Value)->Checked{{\n    match model{{\n'
        for model in chunk:
            unread.holds(model)
            code += f'        {g.lit(model)}=>typed::<{model}>(value),\n'
        code += (f'        _=>check_{i+1}(model,value),\n' if i+1<len(chunks)
                 else '        _=>Err("no such native model".into()),\n')
        code += '    }\n}\n'
    path = g.ROOT/'tests/support'/f'{name}.rs'
    g.write(path, g.HEADER+code)
    subprocess.run(['rustfmt','--edition','2024',str(path)],check=True)


def binary_dispatch(g, unread):
    corpus = json.loads((g.ROOT/'tests/fixtures/binary-shapes.json').read_text())
    model_dispatch(g, unread, 'binary_shape_dispatch', 'Generated native binary response checks, independent wire corpus.',
                   {check['model'] for case in corpus['cases'] for check in case['native_checks']})


def stream_dispatch(g, unread):
    corpus = json.loads((g.ROOT/'tests/fixtures/stream-shapes.json').read_text())
    model_dispatch(g, unread, 'stream_shape_dispatch', 'Generated native event checks, independent stream corpus.',
                   {case['model'] for case in corpus['cases']})
    return {'fixture':'tests/fixtures/stream-shapes.json',
            'operations':[{**op,'cases':[c['id'] for c in corpus['cases']
                           if (c['product'],c['operation'])==(op['product'],op['operation'])]}
                          for op in corpus['operations']], 'cases':len(corpus['cases'])}


def generate(g):
    fixture = g.ROOT/'tests/fixtures/response-shapes.json'
    corpus = json.loads(fixture.read_text())
    operations = corpus['operations']
    seen = set()
    for op in operations:
        key = (op['product'], op['transport'], op['operation'])
        if key in seen:
            raise ValueError(('duplicate response operation', key))
        seen.add(key)
    cases = {}
    for case in corpus['cases']:
        key = (case['product'], case['transport'], case['operation'])
        if key not in seen:
            raise ValueError(('response fixture without operation', case['id']))
        cases.setdefault(key, []).append(case['id'])
    if seen != set(cases):
        raise ValueError(('operation without response fixtures', sorted(seen-set(cases))))
    groups = {}
    ledger = []
    for op in operations:
        key = (op['product'], op['transport'], op['operation'])
        groups.setdefault(key[:2], []).append(op)
        ledger.append({**op, 'cases': cases[key]})
    unread = UnreadModels(g)
    code = '//! Generated response-fixture dispatch; fixtures come from independent references.\n'+IMPORTS+'''pub(super) fn check(product:&str,transport:&str,operation:&str,value:Value)->Checked{
    match (product,transport){
'''
    for product, transport in groups:
        code += f'        ({g.lit(product)},{g.lit(transport)})=>{product}_{transport}_0(operation,value),\n'
    code += '        _=>Err("response fixture dispatch missing product/transport".into()),\n    }\n}\n'
    for (product, transport), rows in groups.items():
        chunks = [rows[i:i+8] for i in range(0,len(rows),8)]
        for i, chunk in enumerate(chunks):
            code += f'fn {product}_{transport}_{i}(operation:&str,value:Value)->Checked{{\n    match operation{{\n'
            arms = {}
            for op in chunk:
                arms.setdefault(op['model'], []).append(op['operation'])
            for model, names in arms.items():
                patterns = '|'.join(g.lit(name) for name in names)
                unread.holds(model)
                code += f'        {patterns}=>typed::<{model}>(value),\n'
            code += (f'        _=>{product}_{transport}_{i+1}(operation,value),\n' if i+1<len(chunks)
                     else '        _=>Err("response fixture dispatch missing operation".into()),\n')
            code += '    }\n}\n'
    path = g.ROOT/'tests/support/response_shape_dispatch.rs'
    g.write(path, g.HEADER+code)
    subprocess.run(['rustfmt','--edition','2024',str(path)],check=True)
    streams = stream_dispatch(g, unread)
    g.write(g.ROOT/'schema/response-shape-coverage.json',json.dumps({
        'checked':corpus['checked'], 'fixture':'tests/fixtures/response-shapes.json',
        'operations':ledger, 'count':len(ledger), 'cases':len(corpus['cases']),
        'streams':streams, 'binary':{'fixture':'tests/fixtures/binary-shapes.json'}},indent=2)+'\n')
    binary_dispatch(g, unread)
    unread.write()
