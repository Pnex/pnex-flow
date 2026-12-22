"""Ported specs for the authentication strategies of the admin API (`auth/strategies.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/auth/strategies_spec.js` (v5.0.12).
The upstream spec calls each strategy with stubbed users, tokens and clients. Here the server has
the users of the spec in `adminAuth` and the sessions in `.sessions.json`, and each test sends the
request that runs the strategy: a login with `POST /auth/token`, or an admin route with or
without a bearer token.
"""

import json

import pytest

from tests import *
from tests.editor_api import PASSWORD_HASH, RedServer, bearer, credentials, login, sessions_file

pytestmark = pytest.mark.timeout(60)

TOKENS_FUNCTION = ("The tokens strategy calls `adminAuth.tokens`, a JavaScript function that `settings.js` gives to "
                   "the runtime: the settings of PNeX Flow are TOML, so the server refuses it at start "
                   "(NotSupported)")

USERS = [("user", "*"), ("reader", "read"), ("blocked", "read"), ("audit-user2", "read"), ("audit-user5", "*"),
         {"username": "owner", "password": PASSWORD_HASH, "permissions": "*", "token": "123456"}]
SESSIONS = {"1234": {"user": "user", "scope": "flows.read"}, "5678": {"user": "barney", "scope": "*"}}

TOKEN_REQUEST = {"client_id": "node-red-editor", "grant_type": "password", "scope": "*", "username": "user",
                 "password": "password"}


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

    @pytest.mark.describe('Audit logging')
    class TestAuditLogging:
        """The `log.audit` events are lines of the log here, and the client is this computer."""

        @pytest.fixture(scope='class')
        def server(self, tmp_path_factory):
            with RedServer(tmp_path_factory.mktemp('audit'), settings={"adminAuth": credentials(*USERS)},
                           verbose=2) as srv:
                yield srv

        @staticmethod
        def _logged(server, event, **fields):
            text = ''.join(f' {name}={value}' for name, value in fields.items())
            return any(f'[audit] {event}{text}' in line and line.rstrip().endswith('ip=127.0.0.1')
                       for line in server.log().splitlines())

        @pytest.mark.it('Includes the client ip for failed credentials')
        def test_failed_credentials(self, server):
            login(server, 'audit-user1', 'badpassword')
            assert self._logged(server, 'auth.login.fail.credentials', username='audit-user1')

        @pytest.mark.it('Includes the client ip for insufficient permissions')
        def test_insufficient_permissions(self, server):
            login(server, 'audit-user2', scope='*')
            assert self._logged(server, 'auth.login.fail.permissions', username='audit-user2')

        @pytest.mark.it('Includes the client ip for authentication errors')
        def test_authentication_errors(self, tmp_path):
            with RedServer(tmp_path, settings={"adminAuth": credentials(("audit-user3", "*"))}, verbose=2) as server:
                # The storage cannot replace a directory with the sessions file.
                (server.user_dir / '.sessions.json').mkdir()
                login(server, 'audit-user3')
                assert self._logged(server, 'auth.login.fail.error', username='audit-user3')

        @pytest.mark.it('Includes the client ip for invalid requests')
        def test_invalid_requests(self, server):
            server.post('/auth/token', {**TOKEN_REQUEST, "username": {"username": "audit-user4"}})
            assert self._logged(server, 'auth.login.fail.invalid-request')

        @pytest.mark.it('Includes the client ip for successful login')
        def test_successful_login(self, server):
            assert login(server, 'audit-user5').status == 200
            assert self._logged(server, 'auth.login', username='audit-user5')

        @pytest.mark.it('Passes the request for invalid bearer tokens')
        def test_invalid_bearer_tokens(self, server):
            server.get('/flows', bearer('9999'))
            assert self._logged(server, 'auth.invalid-token')

        @pytest.mark.it('Passes the request for invalid clients')
        def test_invalid_clients(self, server):
            login(server, 'user', client_id='invalid_id', client_secret='invalid_secret')
            assert self._logged(server, 'auth.invalid-client', client='invalid_id')

    @pytest.mark.describe('Login attempt limits')
    class TestLoginAttemptLimits:
        """`pnex_flow.LoginAttempts` is the counter of the server, with a clock that the test moves. The
        tests with a server send each request from one address."""

        @pytest.mark.it('Blocks a client after 5 failures')
        def test_blocks_a_client_after_5_failures(self, server):
            for _ in range(5):
                assert login(server, 'blocked', 'badpassword').status == 403
            res = login(server, 'blocked', 'password', scope='')
            assert res.status == 429
            assert res.json() == {"error": "invalid_request",
                                  "error_description": "Too many login attempts. Wait 10 minutes and try again"}
            # Another user is not blocked.
            assert login(server, 'reader', 'password', scope='').status == 200

        @pytest.mark.it('Does not block the same user from another client')
        def test_another_client(self):
            attempts = pnex_flow.LoginAttempts()
            assert [attempts.allow('1.1.1.1', 'user') for _ in range(6)] == [True] * 5 + [False]
            assert attempts.allow('2.2.2.2', 'user')

        @pytest.mark.it('Successful login resets the client counter')
        def test_successful_login_resets(self):
            attempts = pnex_flow.LoginAttempts()
            for _ in range(2):
                assert all(attempts.allow('1.1.1.1', 'user') for _ in range(5))
                attempts.clear('1.1.1.1', 'user')
            assert attempts.allow('1.1.1.1', 'user')

        @pytest.mark.it('Blocks a user after 50 failures across clients')
        def test_blocks_a_user_across_clients(self):
            attempts = pnex_flow.LoginAttempts()
            assert all(attempts.allow(f'10.0.0.{i}', 'user') for i in range(10) for _ in range(5))
            assert not attempts.allow('10.0.0.99', 'user')
            assert attempts.allow('10.0.0.99', 'other')

        @pytest.mark.it('Attempts made whilst locked do not extend the lock')
        def test_locked_attempts_do_not_extend_the_lock(self):
            attempts = pnex_flow.LoginAttempts()
            assert all(attempts.allow('1.1.1.1', 'user') for _ in range(5))
            attempts.tick(9 * 60)
            assert not attempts.allow('1.1.1.1', 'user')
            attempts.tick(60)
            assert attempts.allow('1.1.1.1', 'user')

        @pytest.mark.it('Limits the number of tracked attempts')
        def test_limits_the_tracked_attempts(self):
            attempts = pnex_flow.LoginAttempts()
            assert all(attempts.allow('1.1.1.1', 'user') for _ in range(5))
            assert not attempts.allow('1.1.1.1', 'user')
            # Fill the tracker so the oldest entries are evicted.
            attempts.tick(1)
            assert all(attempts.allow('1.1.1.1', f'fill-user-{i}') for i in range(10000))
            assert attempts.allow('1.1.1.1', 'user')

        @pytest.mark.it('Rejects non-string username or password')
        def test_rejects_non_strings(self, server):
            for fields in [{"username": {"username": "user"}}, {"username": ["user"]},
                           {"password": {"password": "password"}}, {"password": ["password"]}]:
                res = server.post('/auth/token', {**TOKEN_REQUEST, **fields})
                assert res.status == 400
                assert res.json()['error'] == 'invalid_request'

        @pytest.mark.it('Counts object usernames against the attempt limit')
        def test_object_usernames(self, server):
            for _ in range(5):
                assert login(server, 'blocked2', 'badpassword').status == 403
            res = server.post('/auth/token', {**TOKEN_REQUEST, "username": {"username": "blocked2"}})
            assert res.status == 400
            assert login(server, 'blocked2', 'badpassword').status == 429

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
