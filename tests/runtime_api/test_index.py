"""Ported specs for the runtime API index (`api/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/index_spec.js` (v5.0.10). Both
upstream tests are named `isStarted`: the first checks `isStarted`, the second `version`. Here the
real server tells both in its diagnostics report (`runtime.isStarted`, `runtime.version`) and in
`GET /settings` (`version`).
"""

import re

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('index')) as srv:
        yield srv


@pytest.mark.describe('runtime-api/index')
class TestRuntimeApiIndex:

    @pytest.mark.it('isStarted')
    def test_is_started(self, server):
        assert server.get('/diagnostics').json()['runtime']['isStarted'] is True

    @pytest.mark.it('isStarted')
    def test_version(self, server):
        version = server.get('/settings').json()['version']
        assert re.match(r'^\d+\.\d+\.\d+(-.*)?$', version)
        assert server.get('/diagnostics').json()['runtime']['version'] == version
