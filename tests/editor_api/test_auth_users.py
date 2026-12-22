"""Ported specs for the users of `adminAuth` (`auth/users.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/auth/users_spec.js` (v5.0.12).
The upstream spec calls `Users.get`, `Users.default` and `Users.authenticate`. Here the server
has the `adminAuth` of the spec, and each test checks the effect: a login with
`POST /auth/token`, the `user` of `GET /settings`, or a session (in `.sessions.json`) of a user.
"""

import pytest

from tests.editor_api import PASSWORD_HASH, RedServer, bearer, login, sessions_file

pytestmark = pytest.mark.timeout(60)

JS_FUNCTION = ("`adminAuth.{0}` as a function is JavaScript code that `settings.js` gives to the runtime: the "
               "settings of PNeX Flow are TOML, so the server refuses it at start (NotSupported)")

FRED = {"username": "fred", "password": PASSWORD_HASH, "permissions": "*"}
PROTOTYPE_NAMES = ["constructor", "__proto__", "toString", "hasOwnProperty"]
SESSIONS = {"fred-token": {"user": "fred", "scope": "*"}, "barney-token": {"user": "barney", "scope": "*"},
            **{f"{name}-token": {"user": name, "scope": "*"} for name in PROTOTYPE_NAMES}}


@pytest.mark.describe('api/auth/users')
class TestAuthUsers:

    @pytest.mark.describe('Initalised with a credentials object, no anon')
    class TestCredentialsNoAnon:

        @pytest.fixture(scope='class')
        def server(self, tmp_path_factory):
            settings = {"adminAuth": {"type": "credentials", "users": FRED}}
            with RedServer(tmp_path_factory.mktemp('users'), settings=settings,
                           files=sessions_file(SESSIONS)) as srv:
                yield srv

        @pytest.mark.describe('#get')
        class TestGet:

            @pytest.mark.it('returns known user')
            def test_returns_known_user(self, server):
                user = server.get('/settings', bearer('fred-token')).json()['user']
                assert user == {"username": "fred", "permissions": "*"}

            @pytest.mark.it('returns null for unknown user')
            def test_returns_null_for_unknown_user(self, server):
                res = server.get('/settings', bearer('barney-token'))
                assert res.status == 401
                assert res.headers['www-authenticate'] == 'Bearer realm="Users", error="invalid_token"'

            @pytest.mark.it('returns null for Object.prototype property names')
            def test_returns_null_for_prototype_names(self, server):
                for name in PROTOTYPE_NAMES:
                    assert server.get('/settings', bearer(f'{name}-token')).status == 401

        @pytest.mark.describe('#default')
        class TestDefault:

            @pytest.mark.it('returns null for default user')
            def test_returns_null_for_default_user(self, server):
                res = server.get('/settings')
                assert res.status == 401
                assert res.text == 'Unauthorized'

        @pytest.mark.describe('#authenticate')
        class TestAuthenticate:

            @pytest.mark.it('authenticates a known user')
            def test_authenticates_a_known_user(self, server):
                res = login(server, 'fred', 'password')
                assert res.status == 200
                user = server.get('/settings', bearer(res.json()['access_token'])).json()['user']
                assert user == {"username": "fred", "permissions": "*"}

            @pytest.mark.it('rejects invalid password for a known user')
            def test_rejects_invalid_password_for_a_known_user(self, server):
                res = login(server, 'fred', 'wrong')
                assert res.status == 403
                assert res.json() == {"error": "invalid_grant", "error_description": "Invalid resource owner credentials"}

            @pytest.mark.it('rejects invalid user')
            def test_rejects_invalid_user(self, server):
                res = login(server, 'barney', 'wrong')
                assert res.status == 403
                assert res.json()['error'] == 'invalid_grant'

            @pytest.mark.it('rejects Object.prototype property names as usernames')
            def test_rejects_prototype_names_as_usernames(self, server):
                for name in PROTOTYPE_NAMES:
                    assert login(server, name, 'password').status == 403

            @pytest.mark.it('rejects a non-string username with a valid password')
            def test_rejects_a_non_string_username(self, server):
                body = {"client_id": "node-red-editor", "grant_type": "password", "scope": "*", "password": "password"}
                for username in [{"username": "fred"}, ["fred"]]:
                    assert server.post('/auth/token', {**body, "username": username}).status == 400

            @pytest.mark.it('rejects a non-string password for a known user')
            def test_rejects_a_non_string_password(self, tmp_path):
                # The bcrypt hash of `123`: the text of the number must not match it.
                hash_123 = '$2b$08$x63X0uoM8V8cjq7SneFINeuEM72pM23lzb11R4TnV54sQ8xLtNHlS'
                user = {"username": "fred", "password": hash_123, "permissions": "*"}
                body = {"client_id": "node-red-editor", "grant_type": "password", "scope": "*", "username": "fred"}
                with RedServer(tmp_path, settings={"adminAuth": {"type": "credentials", "users": user}}) as server:
                    assert server.post('/auth/token', {**body, "password": "123"}).status == 200
                    for password in [['password'], {"a": 'password'}, 123]:
                        assert server.post('/auth/token', {**body, "password": password}).status == 400

    @pytest.mark.describe('Initalised with a credentials object including anon')
    class TestCredentialsWithAnon:

        @pytest.mark.describe('#default')
        class TestDefault:

            @pytest.mark.it('returns default user')
            def test_returns_default_user(self, tmp_path):
                settings = {"adminAuth": {"type": "credentials", "users": [], "default": {"permissions": "*"}}}
                with RedServer(tmp_path, settings=settings) as server:
                    res = server.get('/settings')
                    assert res.status == 200
                    assert res.json()['user'] == {"anonymous": True, "permissions": "*"}

    @pytest.mark.describe('Initialised with a credentials object with user functions')
    class TestUserFunctions:

        @pytest.mark.describe('#get')
        class TestGet:

            @pytest.mark.it('returns null for tokenHeader')
            def test_returns_null_for_tokenheader(self, tmp_path):
                # Without a `tokens` function, no header but `Authorization` holds a token.
                settings = {"adminAuth": {"type": "credentials", "users": FRED}}
                with RedServer(tmp_path, settings=settings, files=sessions_file(SESSIONS)) as server:
                    assert server.get('/flows', {'X-Test-Token': 'fred-token'}).status == 401
                    assert server.get('/flows', bearer('fred-token')).status == 200

            @pytest.mark.skip(reason=JS_FUNCTION.format('users'))
            @pytest.mark.it('delegates get user')
            def test_delegates_get_user(self):
                pass

            @pytest.mark.skip(reason=JS_FUNCTION.format('authenticate'))
            @pytest.mark.it('delegates authenticate user')
            def test_delegates_authenticate_user(self):
                pass

    @pytest.mark.describe('Initialised with bad settings to test else cases')
    class TestBadSettings:

        @pytest.mark.describe('#get')
        class TestGet:

            @pytest.mark.it('should fail to return user fred')
            def test_should_fail_to_return_user_fred(self, tmp_path):
                # With a type that is not `credentials`, the users are not read.
                settings = {"adminAuth": {"type": "foo", "users": FRED}}
                with RedServer(tmp_path, settings=settings, files=sessions_file(SESSIONS)) as server:
                    assert server.get('/flows', bearer('fred-token')).status == 401
                    assert login(server).status == 400

    @pytest.mark.describe('Initialised with default set as function')
    class TestDefaultFunction:

        @pytest.mark.describe('#default')
        class TestDefault:

            @pytest.mark.skip(reason=JS_FUNCTION.format('default'))
            @pytest.mark.it('handles api.default being a function')
            def test_handles_api_default_being_a_function(self):
                pass

    @pytest.mark.describe('Initialised with tokens set as function')
    class TestTokensFunction:

        @pytest.mark.describe('#tokens')
        class TestTokens:

            @pytest.mark.skip(reason=JS_FUNCTION.format('tokens'))
            @pytest.mark.it('handles api.tokens being a function')
            def test_handles_api_tokens_being_a_function(self):
                pass

    @pytest.mark.describe('Initialised with tokens set as function and tokenHeader set as token header name')
    class TestTokensFunctionHeader:

        @pytest.mark.describe('#tokens')
        class TestTokens:

            @pytest.mark.skip(reason=JS_FUNCTION.format('tokens'))
            @pytest.mark.it('handles api.tokens being a function and api.tokenHeader being a header name')
            def test_handles_api_tokens_being_a_function_and_header(self):
                pass
