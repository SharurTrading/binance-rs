# SPDX-FileCopyrightText: 2026 Kevin Monaghan
# SPDX-License-Identifier: MIT-0

"""Catalog pins cite the host that serves their bytes, and agree with each other."""
import json
from pathlib import Path
import re
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[2]
# The documentation hosts refuse a download of these files; the static host serves them.
PINNED = re.compile(
    r'https://bin\.bnbstatic\.com/static/dev-docs/html/en/docs/catalog/'
    r'[\w-]+/api/(rest-api|ws-api|ws-streams)/1\.0\.0/schema\.yaml')
KINDS = {'rest': 'rest-api', 'ws': 'ws-api', 'streams': 'ws-streams'}


def snapshots():
    for path in sorted((ROOT / 'schema').glob('*.json')):
        kind = path.stem.rpartition('-')[2]
        if kind in KINDS:
            yield path, kind, json.loads(path.read_text())


class CatalogPins(unittest.TestCase):
    def test_every_snapshot_pins_its_own_catalog_where_it_is_served(self):
        sources = []
        for path, kind, snapshot in snapshots():
            with self.subTest(snapshot=path.name):
                served = PINNED.fullmatch(snapshot['source'])
                self.assertIsNotNone(served, snapshot['source'])
                self.assertEqual(served[1], KINDS[kind])
                self.assertRegex(snapshot['sha256'], r'^[0-9a-f]{64}$')
                self.assertRegex(snapshot['checked'], r'^\d{4}-\d{2}-\d{2}$')
                sources.append(snapshot['source'])
        self.assertEqual(len(sources), len(set(sources)))

    def test_a_catalog_has_one_pinned_hash_everywhere(self):
        pinned = {snapshot['source']: snapshot['sha256'] for _, _, snapshot in snapshots()}
        corpus = json.loads((ROOT / 'tests/fixtures/response-shapes.json').read_text())
        for source in corpus['sources']:
            self.assertEqual(source['sha256'], pinned[source['url']], source['url'])

        def check(value, path):
            if isinstance(value, dict):
                url = value.get('source') or value.get('url')
                if isinstance(url, str) and url in pinned and 'sha256' in value:
                    self.assertEqual(value['sha256'], pinned[url], path)
                named = re.fullmatch(r'the .+ catalog pinned in (schema/[\w-]+\.json)', str(value.get('sha256_of')))
                if named:
                    self.assertEqual(value['sha256'], json.loads((ROOT / named[1]).read_text())['sha256'], path)
                for member in value.values():
                    check(member, path)
            elif isinstance(value, list):
                for member in value:
                    check(member, path)
        for path in sorted((ROOT / 'schema').glob('*.json')):
            check(json.loads(path.read_text()), path.name)

    def test_no_tracked_file_cites_a_host_that_refuses_the_catalog(self):
        tracked = subprocess.run(['git', 'ls-files', '-z'], cwd=ROOT, capture_output=True, check=True, text=True)
        refused = [name for name in tracked.stdout.split('\0') if name and (ROOT / name).is_file()
                   and re.search(rb'developers\.binance\.(com|info)/[^\s")]*schema\.yaml', (ROOT / name).read_bytes())]
        self.assertEqual(refused, [])


if __name__ == '__main__':
    unittest.main()
