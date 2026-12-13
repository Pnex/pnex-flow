"""Ported specs for the metrics of the update check.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/telemetry/metrics/01-core_spec.js`
(v5.0.10). Upstream calls the metrics module. Here
`Telemetry.gather()` gives all the metrics, each `a.b` key as a nested object, as `gather` of
`telemetry/index.js` sends them.
"""

import platform

import pytest

from tests import *


def _gather(stored=None, version='5.0.9'):
    from tests.runtime.test_settings import Storage
    settings = pnex_flow.RuntimeSettings({})
    settings.load(Storage(stored or {}))
    telemetry = pnex_flow.Telemetry(settings, version)
    return telemetry.gather()


@pytest.mark.describe('telemetry metrics/01-core')
class TestCore:

    @pytest.mark.it('reports core metrics')
    def test_reports_core_metrics(self):
        assert _gather({"instanceId": "1234"})['instanceId'] == '1234'
