"""Ported specs for the credentials route of the editor (`editor/credentials.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/credentials_spec.js`
(v5.0.12). The upstream spec stubs `runtime.flows.getNodeCredentials`. Here the server answers with
the credentials that a deploy stored: the passwords are never sent, only `has_<name>`.
"""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

FLOWS = [
    {"id": "f1", "type": "tab", "label": "Flow 1"},
    {"id": "n1", "type": "http request", "z": "f1", "url": "http://127.0.0.1:9/", "x": 10, "y": 10,
     "wires": [[]], "credentials": {"user": "abc", "password": "secret"}},
]


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('credentials')) as srv:
        res = srv.post('/flows', {"flows": FLOWS}, {'Node-RED-API-Version': 'v2'})
        assert res.status == 200
        yield srv


@pytest.mark.describe('api/editor/credentials')
class TestEditorCredentials:

    @pytest.mark.it('returns stored credentials')
    def test_returns_stored_credentials(self, server):
        # The editor asks with the type in its dashed form (`RED.nodes.getCredentialsURL`).
        res = server.get('/credentials/http-request/n1')
        assert res.status == 200
        assert res.headers['content-type'].startswith('application/json')
        assert res.json() == {"user": "abc", "has_password": True}

    @pytest.mark.it('returns any error')
    def test_returns_any_error(self, server):
        # Upstream `runtime.flows.getNodeCredentials` has no error: a node without credentials has
        # none, so the answer is an empty object.
        res = server.get('/credentials/unknown-type/n2')
        assert res.status == 200
        assert res.headers['content-type'].startswith('application/json')
        assert res.json() == {}
