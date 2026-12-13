"""Ported specs for the OAuth2 clients of the admin API (`auth/clients.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/auth/clients_spec.js` (v5.0.10).
The upstream spec calls `Clients.get`. Here each test logs in with `POST /auth/token`: the client
password strategy accepts a known client and refuses another one.
"""

import pytest

from tests.editor_api import RedServer, credentials, login

pytestmark = pytest.mark.timeout(60)


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    settings = {"adminAuth": credentials(("fred", "*"))}
    with RedServer(tmp_path_factory.mktemp('clients'), settings=settings) as srv:
        yield srv


@pytest.mark.describe('api/auth/clients')
class TestAuthClients:

    @pytest.mark.it('finds the known editor client')
    def test_finds_the_known_editor_client(self, server):
        res = login(server, client_id='node-red-editor')
        assert res.status == 200
        assert res.json()['access_token']

    @pytest.mark.it('finds the known admin client')
    def test_finds_the_known_admin_client(self, server):
        res = login(server, client_id='node-red-admin')
        assert res.status == 200
        assert res.json()['access_token']

    @pytest.mark.it('returns null for unknown client')
    def test_returns_null_for_unknown_client(self, server):
        res = login(server, client_id='unknown-client')
        assert res.status == 401
        assert res.text == 'Unauthorized'
