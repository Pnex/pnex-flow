"""Ported specs for Node-RED's proxy helper.

Upstream: `3rd-party/node-red/test/nodes/core/network/lib/proxyHelper_spec.js` (v5.0.12).

The spec builds its 239 `it()` in a `testProxyUrl()` helper while it mutates one `env` object
between calls, so each case is recorded from the upstream file by
`scripts/extract_proxy_helper_cases.cjs` into `tests/resources/proxy_helper_cases.json`: the
describe path, the it title, a copy of `env` at that point, the input, the options and the
expected proxy. Each case becomes one test here, with the same titles, that calls the Rust port
(`network_nodes::proxy_helper`) through `pnex_flow.proxy_for_url`.
"""

import json
from pathlib import Path

import pytest

from tests import *

CASES = json.loads((Path(__file__).parents[2] / "resources" / "proxy_helper_cases.json").read_text(encoding="utf8"))


def _input(value):
    # The recorder writes JS `undefined` as {"$undefined": true}: both it and null are "no URL".
    if isinstance(value, dict) and value.get("$undefined") is True:
        return None
    return value


def _make_test(case):
    def test(self):
        actual = pnex_flow.proxy_for_url(_input(case["input"]), case["env"], case["options"])
        assert actual == case["expected"]

    return pytest.mark.it(case["it"])(test)


def _build():
    classes = {}
    for index, case in enumerate(CASES["cases"]):
        path = tuple(case["describe"])
        cls = classes.get(path)
        if cls is None:
            cls = type(f"TestProxyHelper{len(classes):03d}", (), {})
            # Stack the describe markers like decorators: inner first, so the outer one ends first in the title.
            for title in reversed(path):
                cls = pytest.mark.describe(title)(cls)
            classes[path] = cls
            globals()[cls.__name__] = cls
        setattr(cls, f"test_{index:04d}", _make_test(case))


_build()
