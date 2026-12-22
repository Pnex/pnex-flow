"""Ported specs for the diagnostics route of the admin API (`admin/diagnostics.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/admin/diagnostics_spec.js`
(v5.0.12). The upstream spec stubs the report. Here the server builds the real report of
`runtime/lib/api/diagnostics.js`.
"""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)


def _check_report(res):
    assert res.status == 200
    report = res.json()
    assert report['report'] == 'diagnostics'
    assert report['scope'] == 'basic'
    assert report['runtime']['version'] == '5.0.12'
    assert report['runtime']['isStarted'] is True
    assert 'node-red' in report['runtime']['modules']


@pytest.mark.describe('api/editor/diagnostics')
class TestDiagnostics:

    @pytest.mark.it('returns the diagnostics report when explicitly enabled')
    def test_explicitly_enabled(self, tmp_path):
        with RedServer(tmp_path, settings={"diagnostics": {"ui": True, "enabled": True}}) as server:
            res = server.get('/diagnostics')
            _check_report(res)
            assert res.json()['runtime']['settings']['httpAdminRoot'] == 'UNSET'

    @pytest.mark.it('returns the diagnostics report when not explicitly enabled (implicitly enabled)')
    def test_implicitly_enabled(self, tmp_path):
        with RedServer(tmp_path, settings={"diagnostics": {}}) as server:
            _check_report(server.get('/diagnostics'))

    @pytest.mark.it('should error when setting is disabled')
    def test_disabled(self, tmp_path):
        with RedServer(tmp_path, settings={"diagnostics": {"ui": True, "enabled": False}}) as server:
            res = server.get('/diagnostics')
            assert res.status == 403
            assert res.json() == {"code": "diagnostics.disabled", "message": "diagnostics are disabled"}
