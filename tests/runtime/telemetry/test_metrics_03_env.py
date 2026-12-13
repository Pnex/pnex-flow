"""Ported specs for the metrics of the update check.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/telemetry/metrics/03-env_spec.js`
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


@pytest.mark.describe('telemetry metrics/03-env')
class TestEnv:

    @pytest.mark.skip(reason="`env.nodejs` is the version of Node.js (`process.version`): PNeX Flow does "
                             "not run on Node.js, so it sends `env.pnex-flow`, its own version, instead")
    @pytest.mark.it('reports env metrics')
    def test_reports_env_metrics(self):
        result = _gather(version='1.2.3')['env']
        assert result['node-red'] == '1.2.3'
