"""Ported specs for the authentication routes of the admin API (`auth/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/auth/index_spec.js` (v5.0.12).
The upstream spec calls `ensureClientSecret`, `revoke`, `login` and `needsPermission` with stubs.
Here each test sends the request of the route to the real server and checks the response.
"""

import pytest

from tests.editor_api import CORS_FUNCTION, RedServer, bearer, credentials, login, sessions_file

pytestmark = pytest.mark.timeout(60)

PASSPORT = ("An `adminAuth` strategy is a Passport.js strategy, a Node.js module that the runtime loads with "
            "`require`: PNeX Flow has no Node.js module loader, so the server refuses it at start (NotSupported)")

HTTP_IN = [
    {"id": "f1", "type": "tab"},
    {"id": "in", "z": "f1", "type": "http in", "url": "/node", "method": "post", "wires": [["out"]]},
    {"id": "out", "z": "f1", "type": "http response", "wires": []},
]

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

    @pytest.mark.describe('needsPermission origin check')
    class TestNeedsPermissionOriginCheck:
        """`POST /nodes` is the admin route: its handler answers 400, and the origin check 403."""

        TRUSTED = {"httpAdminCors": {"origin": "http://trusted.example"}}

        @pytest.fixture(scope='class')
        def plain(self, tmp_path_factory):
            with RedServer(tmp_path_factory.mktemp('origin'), flows=HTTP_IN, verbose=2) as srv:
                yield srv

        @staticmethod
        def _post(srv, **headers):
            return srv.post('/nodes', {}, {k.replace('_', '-'): v for k, v in headers.items()}).status

        @pytest.mark.it('allows POST without an Origin header')
        def test_no_origin(self, plain):
            assert self._post(plain) == 400

        @pytest.mark.it('allows same-origin POST')
        def test_same_origin(self, plain):
            assert self._post(plain, Host='localhost:1880', Origin='http://localhost:1880') == 400

        @pytest.mark.it('allows same-origin POST via X-Forwarded-Host')
        def test_forwarded_host(self, plain):
            assert self._post(plain, X_Forwarded_Host='public.example', Origin='https://public.example') == 400

        @pytest.mark.it('rejects cross-origin POST')
        def test_cross_origin(self, plain):
            assert self._post(plain, Host='localhost:1880', Origin='http://evil.example') == 403
            assert '[audit] api.origin.reject' in plain.log()

        @pytest.mark.it('rejects opaque "null" origin POST')
        def test_null_origin(self, plain):
            assert self._post(plain, Origin='null') == 403

        @pytest.mark.it('allows cross-origin GET')
        def test_cross_origin_get(self, plain):
            assert plain.get('/flows', {'Origin': 'http://evil.example'}).status == 200

        @pytest.mark.it('allows cross-origin POST permitted by httpAdminCors')
        def test_permitted(self, tmp_path):
            with RedServer(tmp_path, settings=self.TRUSTED) as srv:
                assert self._post(srv, Origin='http://trusted.example') == 400

        @pytest.mark.it('rejects cross-origin POST not permitted by httpAdminCors')
        def test_not_permitted(self, tmp_path):
            with RedServer(tmp_path, settings=self.TRUSTED) as srv:
                assert self._post(srv, Origin='http://evil.example') == 403

        @pytest.mark.skip(reason=CORS_FUNCTION)
        @pytest.mark.it('rejects if httpAdminCors origin function errors')
        def test_function_errors(self):
            pass

        @pytest.mark.it('does not affect cross-origin POST to httpNode routes on the same root')
        def test_http_node(self, plain):
            res = plain.post('/node', {}, {'Host': 'localhost:1880', 'Origin': 'http://evil.example'})
            assert res.status == 200

    @pytest.mark.describe('genericStrategy')
    class TestGenericStrategy:

        @pytest.mark.skip(reason=PASSPORT)
        @pytest.mark.it('includes the request when logging a strategy error')
        def test_includes_the_request(self):
            pass
