"""Ported specs for the authentication routes of the admin API (`auth/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/auth/index_spec.js` (v5.0.10).
The upstream spec calls `ensureClientSecret`, `revoke`, `login` and `needsPermission` with stubs.
Here each test sends the request of the route to the real server and checks the response.
"""

import pytest

from tests.editor_api import RedServer, bearer, credentials, login, sessions_file

pytestmark = pytest.mark.timeout(60)

PASSPORT = ("An `adminAuth` strategy is a Passport.js strategy, a Node.js module that the runtime loads with "
            "`require`: PNeX Flow has no Node.js module loader, so the server refuses it at start (NotSupported)")

SESSIONS = {"all": {"user": "fred", "scope": "*"}, "reader": {"user": "fred", "scope": "read"}}


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('auth'), settings={"adminAuth": credentials(("fred", "*"))},
                   files=sessions_file(SESSIONS)) as srv:
        yield srv


@pytest.mark.describe('api/auth/index')
class TestAuthIndex:

    @pytest.mark.describe('ensureClientSecret')
    class TestEnsureClientSecret:

        @pytest.mark.it('leaves client_secret alone if not present')
        def test_leaves_client_secret_alone(self, server):
            # A client_secret of the request is kept: this one is not the secret of the client.
            assert login(server, client_secret='test_value').status == 401

        @pytest.mark.it('applies a default client_secret if not present')
        def test_applies_a_default_client_secret(self, server):
            assert login(server).status == 200

    @pytest.mark.describe('revoke')
    class TestRevoke:

        @pytest.mark.it('revokes a token')
        def test_revokes_a_token(self, server):
            token = login(server).json()['access_token']
            res = server.post('/auth/revoke', {"token": token}, bearer(token))
            assert res.status == 200
            assert server.get('/flows', bearer(token)).status == 401

    @pytest.mark.describe('login')
    class TestLogin:

        @pytest.mark.it('returns login details - credentials')
        def test_returns_login_details_credentials(self, server):
            res = server.get('/auth/login')
            assert res.status == 200
            assert res.json() == {"type": "credentials", "prompts": [
                {"id": "username", "type": "text", "label": "user.username"},
                {"id": "password", "type": "password", "label": "user.password"}]}

        @pytest.mark.it('returns login details - none')
        def test_returns_login_details_none(self, tmp_path):
            with RedServer(tmp_path) as srv:
                assert srv.get('/auth/login').json() == {}

        @pytest.mark.skip(reason=PASSPORT)
        @pytest.mark.it('returns login details - strategy')
        def test_returns_login_details_strategy(self):
            pass

    @pytest.mark.describe('needsPermission')
    class TestNeedsPermission:

        @pytest.mark.it('no-ops if adminAuth not set')
        def test_no_ops_if_adminauth_not_set(self, tmp_path):
            with RedServer(tmp_path) as srv:
                assert srv.get('/flows').status == 200
                assert 'user' not in srv.get('/settings').json()

        @pytest.mark.it('skips auth if req.user undefined')
        def test_skips_auth_if_req_user_undefined(self, server):
            # The routes without a permission need no user.
            assert server.get('/auth/login').status == 200
            assert server.get('/theme').status == 200
            assert server.get('/flows').status == 401

        @pytest.mark.it('passes for valid user permission')
        def test_passes_for_valid_user_permission(self, server):
            assert server.get('/flows', bearer('reader')).status == 200

        @pytest.mark.it('rejects for invalid user permission')
        def test_rejects_for_invalid_user_permission(self, server):
            res = server.post('/flows', [], bearer('reader'))
            assert res.status == 401
            assert res.body == b''
