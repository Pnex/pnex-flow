"""Ported specs for the metrics of the update check.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/telemetry/metrics/02-os_spec.js`
(v5.0.12). Upstream calls the metrics module. Here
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


@pytest.mark.describe('telemetry metrics/02-os')
class TestOs:

    @pytest.mark.it('reports os metrics')
    def test_reports_os_metrics(self):
        result = _gather()['os']
        assert {'type', 'release', 'arch'} <= set(result)
        if platform.system() == 'Linux':
            assert result['type'] == 'Linux'
            assert result['release'] == platform.release()
        assert result['arch'] in ('x64', 'arm64', 'arm', 'ia32', platform.machine())
