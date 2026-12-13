"""The upstream meta spec `test/unit/_spec.js` (v5.0.10).

Upstream checks that each `.js` file of the runtime has a `_spec.js` file. The PNeX Flow form of
the rule: each upstream `_spec.js` file with an `it()` has a port, registered in
`scripts/specs_diff.json`, and the pytest file of the port exists and is not empty.
"""

import json
import re
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
NODE_RED = ROOT / '3rd-party' / 'node-red'


@pytest.mark.describe('_spec.js')
class TestSpecFiles:

    @pytest.mark.it('is checking if all .js files have a corresponding _spec.js test file.')
    def test_all_specs_are_ported(self):
        registry = json.loads((ROOT / 'scripts' / 'specs_diff.json').read_text())
        ported = {spec: ROOT / 'tests' / test for group in registry for _, test, spec in group['nodes']}
        errors = []
        for spec in sorted(NODE_RED.glob('test/**/*_spec.js')):
            name = spec.relative_to(NODE_RED).as_posix()
            if 'node_modules' in spec.parts or not re.search(r'\bit(\.skip)?\(', spec.read_text()):
                continue
            test = ported.get(name)
            if test is None:
                errors.append(name)
            elif not test.is_file() or test.stat().st_size == 0:
                errors.append(f"[empty] {name}")
        assert not errors, "Missing/empty ports:\n\t" + "\n\t".join(errors)
