"""Ported specs for the HTTP API setup (`editor-api/lib/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/index_spec.js` (v5.0.12).
The upstream spec stubs the editor, admin and auth routers and looks into the express stack.
Here each test starts the real server with the settings of the spec and checks the routes it
answers. The `[web]` table cannot hold a JavaScript function, so `httpAdminMiddleware` is never
one.
"""

import pytest
from websockets.sync.client import connect

from tests.editor_api import RedServer, bearer, credentials, login

pytestmark = pytest.mark.timeout(60)

JS_MIDDLEWARE = ("`httpAdminMiddleware` is a JavaScript function (an express middleware): the "
                 "settings of PNeX Flow are TOML and the runtime has no JavaScript HTTP stack")
HTTP_ADMIN = ("`RED.httpAdmin` lets a JavaScript node module add an admin route that reads `req.body`: PNeX Flow "
              "node types are Rust (D5), and only the `/auth` routes read a form")
PASSPORT = ("An `adminAuth` strategy is a Passport.js strategy, a Node.js module that the runtime "
            "loads with `require`: PNeX Flow has no Node.js module loader")


@pytest.mark.describe('api/index')
class TestApiIndex:

    @pytest.mark.it('does not setup admin api if httpAdminRoot is false')
    def test_does_not_setup_admin_api(self, tmp_path):
        with RedServer(tmp_path, settings={"httpAdminRoot": False}) as server:
            assert server.get('/flows').status == 404
            assert server.get('/').status == 404
            assert server.get('/auth/login').status == 404

    @pytest.mark.describe('initalises admin api without adminAuth')
    class TestWithoutAdminAuth:

        @pytest.fixture(scope='class')
        def server(self, tmp_path_factory):
            with RedServer(tmp_path_factory.mktemp('api')) as srv:
                yield srv

        @pytest.mark.it('exposes the editor')
        def test_exposes_the_editor(self, server):
            assert server.get('/?editor').status == 200

        @pytest.mark.it('exposes the admin api')
        def test_exposes_the_admin_api(self, server):
            assert server.get('/flows').status == 200

        @pytest.mark.it('exposes the auth api')
        def test_exposes_the_auth_api(self, server):
            res = server.get('/auth/login')
            assert res.status == 200
            assert res.json() == {}

    @pytest.mark.describe('initalises admin api without editor')
    class TestWithoutEditor:

        @pytest.fixture(scope='class')
        def server(self, tmp_path_factory):
            with RedServer(tmp_path_factory.mktemp('api'), settings={"disableEditor": True}) as srv:
                yield srv

        @pytest.mark.it('does not expose the editor')
        def test_does_not_expose_the_editor(self, server):
            assert server.get('/').status == 404

        @pytest.mark.it('exposes the admin api')
        def test_exposes_the_admin_api(self, server):
            assert server.get('/flows').status == 200

        @pytest.mark.it('exposes the auth api')
        def test_exposes_the_auth_api(self, server):
            assert server.get('/auth/login').status == 200

    @pytest.mark.describe('initialises api with admin middleware')
    class TestAdminMiddleware:

        @pytest.mark.it('ignores non-function values')
        def test_ignores_non_function_values(self, tmp_path):
            with RedServer(tmp_path, settings={"httpAdminMiddleware": "not a function"}) as server:
                assert server.get('/flows').status == 200

        @pytest.mark.skip(reason=JS_MIDDLEWARE)
        @pytest.mark.it('only accepts functions as middleware')
        def test_only_accepts_functions_as_middleware(self):
            pass

    @pytest.mark.describe('initialises api with authentication enabled')
    class TestAuthentication:

        @pytest.mark.skip(reason=PASSPORT)
        @pytest.mark.it('enables an oauth/openID based authentication mechanism')
        def test_enables_an_oauth_openid_based_authentication_mechanism(self):
            pass

        @pytest.mark.it('enables password protection')
        def test_enables_password_protection(self, tmp_path):
            with RedServer(tmp_path, settings={"adminAuth": credentials(("fred", "*"))}) as server:
                assert server.get('/flows').status == 401
                assert server.get('/auth/login').json()['type'] == 'credentials'
                token = login(server).json()['access_token']
                assert server.get('/flows', bearer(token)).status == 200

    @pytest.mark.describe('initialises api with custom cors config')
    class TestCors:

        @staticmethod
        def _preflight(server):
            return server.request('OPTIONS', '/flows', headers={
                'Origin': 'https://other.example', 'Access-Control-Request-Method': 'PUT'})

        @pytest.mark.it('uses default cors middleware when user settings absent')
        def test_uses_default_cors_middleware(self, tmp_path):
            with RedServer(tmp_path) as server:
                assert 'access-control-allow-origin' not in self._preflight(server).headers
                res = server.get('/flows', {'Origin': 'https://other.example'})
                assert 'access-control-allow-origin' not in res.headers

        @pytest.mark.it('enables custom cors middleware when settings present')
        def test_enables_custom_cors_middleware(self, tmp_path):
            cors = {"origin": "*", "methods": "GET,PUT,POST,DELETE"}
            with RedServer(tmp_path, settings={"httpAdminCors": cors}) as server:
                res = self._preflight(server)
                assert res.headers['access-control-allow-origin'] == '*'
                assert 'PUT' in res.headers['access-control-allow-methods']
                res = server.get('/flows', {'Origin': 'https://other.example'})
                assert res.headers['access-control-allow-origin'] == '*'

    @pytest.mark.describe('parses urlencoded bodies')
    class TestParsesUrlencodedBodies:

        @pytest.mark.skip(reason=HTTP_ADMIN)
        @pytest.mark.it('parses requests without an origin')
        def test_urlencoded_1(self):
            pass

        @pytest.mark.skip(reason=HTTP_ADMIN)
        @pytest.mark.it('parses same-origin requests')
        def test_urlencoded_2(self):
            pass

        @pytest.mark.skip(reason=HTTP_ADMIN)
        @pytest.mark.it('does not parse cross-origin requests')
        def test_urlencoded_3(self):
            pass

        @pytest.mark.skip(reason=HTTP_ADMIN)
        @pytest.mark.it('parses cross-origin requests allowed by httpAdminCors')
        def test_urlencoded_4(self):
            pass

        @pytest.mark.skip(reason=HTTP_ADMIN)
        @pytest.mark.it('still parses json for cross-origin requests')
        def test_urlencoded_5(self):
            pass

    @pytest.mark.describe('editor start')
    class TestEditorStart:

        @pytest.mark.it('cannot be started when editor is disabled')
        def test_cannot_be_started_when_editor_is_disabled(self, tmp_path):
            with RedServer(tmp_path, settings={"disableEditor": True}) as server:
                with pytest.raises(Exception):
                    connect(server.ws_url(), open_timeout=3).close()
                assert server.get('/flows').status == 200

        @pytest.mark.it('can be started when editor enabled')
        def test_can_be_started_when_editor_enabled(self, tmp_path):
            with RedServer(tmp_path) as server:
                with connect(server.ws_url(), open_timeout=3) as ws:
                    ws.send('{"auth":"x"}')
                    assert ws.recv(timeout=3) == '{"auth":"ok"}'
