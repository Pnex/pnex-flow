"""Ported specs for the authentication strategies of the admin API (`auth/strategies.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/auth/strategies_spec.js` (v5.0.10).
The upstream spec calls each strategy with stubbed users, tokens and clients. Here the server has
the users of the spec in `adminAuth` and the sessions in `.sessions.json`, and each test sends the
request that runs the strategy: a login with `POST /auth/token`, or an admin route with or
without a bearer token.
"""

import json

import pytest

from tests.editor_api import PASSWORD_HASH, RedServer, bearer, credentials, login, sessions_file

pytestmark = pytest.mark.timeout(60)

TOKENS_FUNCTION = ("The tokens strategy calls `adminAuth.tokens`, a JavaScript function that `settings.js` gives to "
                   "the runtime: the settings of PNeX Flow are TOML, so the server refuses it at start "
                   "(NotSupported)")

USERS = [("user", "*"), ("reader", "read"), ("blocked", "read"),
         {"username": "owner", "password": PASSWORD_HASH, "permissions": "*", "token": "123456"}]
SESSIONS = {"1234": {"user": "user", "scope": "flows.read"}, "5678": {"user": "barney", "scope": "*"}}


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('strategies'), settings={"adminAuth": credentials(*USERS)},
                   files=sessions_file(SESSIONS)) as srv:
        yield srv


@pytest.mark.describe('api/auth/strategies')
class TestAuthStrategies:

    @pytest.mark.describe('Password Token Exchange')
    class TestPasswordTokenExchange:

        @pytest.mark.it('Handles authentication failure')
        def test_handles_authentication_failure(self, server):
            res = login(server, 'user', 'wrong', scope='scope')
            assert res.status == 403
            assert res.json() == {"error": "invalid_grant", "error_description": "Invalid resource owner credentials"}

        @pytest.mark.it('Handles scope overreach')
        def test_handles_scope_overreach(self, server):
            res = login(server, 'reader', scope='*')
            assert res.status == 403
            assert res.json()['error'] == 'invalid_grant'

        @pytest.mark.it('Creates new token on authentication success')
        def test_creates_new_token_on_authentication_success(self, server):
            res = login(server, 'user', scope='read', client_id='node-red-admin')
            assert res.status == 200
            body = res.json()
            assert body['token_type'] == 'Bearer'
            session = json.loads((server.user_dir / '.sessions.json').read_text())[body['access_token']]
            assert session['user'] == 'user'
            assert session['client'] == 'node-red-admin'
            assert session['scope'] == ['read']

        @pytest.mark.it('Uses provided token on authentication success and token provided')
        def test_uses_provided_token(self, server):
            res = login(server, 'owner', scope='read')
            assert res.status == 200
            assert res.json() == {"access_token": "123456", "token_type": "Bearer"}

        @pytest.mark.it('Handles authentication rejecting')
        def test_handles_authentication_rejecting(self, tmp_path):
            # A password that is not a bcrypt hash makes the check fail.
            users = {"username": "rejecting-user", "password": "not a hash", "permissions": "*"}
            with RedServer(tmp_path, settings={"adminAuth": credentials(users)}) as server:
                res = login(server, 'rejecting-user')
                assert res.status == 403
                assert res.json()['error'] == 'invalid_grant'

        @pytest.mark.it('Handles token creation rejecting')
        def test_handles_token_creation_rejecting(self, tmp_path):
            with RedServer(tmp_path, settings={"adminAuth": credentials(("user", "*"))}) as server:
                # The storage cannot replace a directory with the sessions file.
                (server.user_dir / '.sessions.json').mkdir()
                res = login(server, 'user', scope='read')
                assert res.status == 403
                assert res.json()['error'] == 'invalid_grant'

    @pytest.mark.describe('Anonymous Strategy')
    class TestAnonymousStrategy:

        @pytest.mark.it('Succeeds if anon user enabled')
        def test_succeeds_if_anon_user_enabled(self, tmp_path):
            settings = {"adminAuth": credentials(("user", "*"), default={"permissions": "*"})}
            with RedServer(tmp_path, settings=settings) as server:
                assert server.get('/flows').status == 200
                assert server.get('/settings').json()['user'] == {"anonymous": True, "permissions": "*"}

        @pytest.mark.it('Fails if anon user not enabled')
        def test_fails_if_anon_user_not_enabled(self, server):
            res = server.get('/flows')
            assert res.status == 401
            assert res.headers['www-authenticate'] == 'Bearer realm="Users"'

    @pytest.mark.describe('Tokens Strategy')
    class TestTokensStrategy:

        @pytest.mark.skip(reason=TOKENS_FUNCTION)
        @pytest.mark.it('Succeeds if tokens user enabled custom header')
        def test_succeeds_if_tokens_user_enabled_custom_header(self):
            pass

        @pytest.mark.skip(reason=TOKENS_FUNCTION)
        @pytest.mark.it('Succeeds if tokens user enabled default header')
        def test_succeeds_if_tokens_user_enabled_default_header(self):
            pass

        @pytest.mark.skip(reason=TOKENS_FUNCTION)
        @pytest.mark.it('Fails if tokens user not enabled')
        def test_fails_if_tokens_user_not_enabled(self):
            pass

    @pytest.mark.describe('Bearer Strategy')
    class TestBearerStrategy:

        @pytest.mark.it('Rejects invalid token')
        def test_rejects_invalid_token(self, server):
            res = server.get('/flows', bearer('9999'))
            assert res.status == 401
            assert res.headers['www-authenticate'] == 'Bearer realm="Users", error="invalid_token"'

        @pytest.mark.it('Accepts valid token')
        def test_accepts_valid_token(self, server):
            # The scope of the session applies: `flows.read`, not `flows.write`.
            assert server.get('/flows', bearer('1234')).status == 200
            assert server.post('/flows', [], bearer('1234')).status == 401

        @pytest.mark.it('Fail if no user for token')
        def test_fail_if_no_user_for_token(self, server):
            res = server.get('/flows', bearer('5678'))
            assert res.status == 401
            assert res.headers['www-authenticate'] == 'Bearer realm="Users", error="invalid_token"'

    @pytest.mark.describe('Client Password Strategy')
    class TestClientPasswordStrategy:

        @pytest.mark.it('Accepts valid client')
        def test_accepts_valid_client(self, server):
            assert login(server, 'user', client_secret='not_available').status == 200

        @pytest.mark.it('Rejects invalid client secret')
        def test_rejects_invalid_client_secret(self, server):
            res = login(server, 'user', client_secret='invalid_secret')
            assert res.status == 401
            assert res.text == 'Unauthorized'

        @pytest.mark.it('Rejects invalid client id')
        def test_rejects_invalid_client_id(self, server):
            res = login(server, 'user', client_id='invalid_id', client_secret='invalid_secret')
            assert res.status == 401

        @pytest.mark.it('Blocks after 5 failures')
        def test_blocks_after_5_failures(self, server):
            for _ in range(5):
                assert login(server, 'blocked', 'badpassword').status == 403
            res = login(server, 'blocked', 'badpassword')
            assert res.status == 500
            assert res.json() == {"error": "server_error",
                                  "error_description": "Too many login attempts. Wait 10 minutes and try again"}
            # The good password is refused too, until the window ends.
            assert login(server, 'blocked', 'password', scope='').status == 500
            # Another user is not blocked.
            assert login(server, 'reader', 'password', scope='').status == 200
