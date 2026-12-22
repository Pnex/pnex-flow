"""Ported specs for the access tokens of the admin API (`auth/tokens.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/auth/tokens_spec.js` (v5.0.12).
The upstream spec gives `Tokens.init` a stubbed storage. Here the storage is the real one: the
sessions are in `<userDir>/.sessions.json`, and each test uses a token on an admin route.
"""

import json
import time

import pytest
from websockets.exceptions import ConnectionClosed
from websockets.sync.client import connect

from tests.editor_api import RedServer, bearer, credentials, login, sessions_file

pytestmark = pytest.mark.timeout(60)

STRATEGY_CODE = ("An exchange code comes only from a login with an `adminAuth` strategy (a Passport.js strategy, "
                 "a Node.js module): PNeX Flow has no Node.js module loader, so it never issues a code")

ADMIN_AUTH = credentials(("fred", "*"))


def _sessions(server):
    return json.loads((server.user_dir / '.sessions.json').read_text())


@pytest.mark.describe('api/auth/tokens')
class TestAuthTokens:

    @pytest.mark.describe('#init')
    class TestInit:

        @pytest.mark.it('loads sessions')
        def test_loads_sessions(self, tmp_path):
            files = sessions_file({"1234": {"user": "fred", "scope": "*"}})
            with RedServer(tmp_path, settings={"adminAuth": ADMIN_AUTH}, files=files) as server:
                assert server.get('/flows', bearer('1234')).status == 200

    @pytest.mark.describe('#get')
    class TestGet:

        @pytest.mark.it('returns a valid token')
        def test_returns_a_valid_token(self, tmp_path):
            files = sessions_file({"1234": {"user": "fred", "scope": "*"}})
            with RedServer(tmp_path, settings={"adminAuth": ADMIN_AUTH}, files=files) as server:
                assert server.get('/settings', bearer('1234')).json()['user']['username'] == 'fred'

        @pytest.mark.it('returns null for an invalid token')
        def test_returns_null_for_an_invalid_token(self, tmp_path):
            with RedServer(tmp_path, settings={"adminAuth": ADMIN_AUTH}, files=sessions_file({})) as server:
                assert server.get('/flows', bearer('1234')).status == 401

        @pytest.mark.it('returns null for an expired token')
        def test_returns_null_for_an_expired_token(self, tmp_path):
            expires = int(time.time() * 1000) + 2000
            files = sessions_file({"1234": {"user": "fred", "scope": "*", "expires": expires}})
            with RedServer(tmp_path, settings={"adminAuth": ADMIN_AUTH}, files=files) as server:
                assert server.get('/flows', bearer('1234')).status == 200
                time.sleep(max(0, expires / 1000 - time.time()) + 0.2)
                assert server.get('/flows', bearer('1234')).status == 401
                # The storage saved the sessions without the expired one.
                assert _sessions(server) == {}

        @pytest.mark.it('does not return a token inherited from Object.prototype')
        def test_does_not_return_an_inherited_token(self, tmp_path):
            files = sessions_file({"5678": {"user": "fred", "scope": "*"}})
            with RedServer(tmp_path, settings={"adminAuth": ADMIN_AUTH}, files=files) as server:
                for token in ('constructor', '__proto__', 'hasOwnProperty'):
                    assert server.get('/flows', bearer(token)).status == 401

        @pytest.mark.it('returns a valid api token')
        def test_returns_a_valid_api_token(self, tmp_path):
            admin_auth = {**ADMIN_AUTH, "tokens": [{"token": "1234", "user": "fred", "scope": "*"}]}
            with RedServer(tmp_path, settings={"adminAuth": admin_auth}) as server:
                assert server.get('/settings', bearer('1234')).json()['user']['username'] == 'fred'

    @pytest.mark.describe('#create')
    class TestCreate:

        @pytest.mark.it('creates a token')
        def test_creates_a_token(self, tmp_path):
            with RedServer(tmp_path, settings={"adminAuth": {**ADMIN_AUTH, "sessionExpiryTime": 10}}) as server:
                expected = int(time.time() * 1000) + 10000
                res = login(server, scope='read')
                assert res.status == 200
                assert res.json()['expires_in'] == 10
                sessions = _sessions(server)
                assert list(sessions) == [res.json()['access_token']]
                session = sessions[res.json()['access_token']]
                assert session['user'] == 'fred'
                assert session['client'] == 'node-red-editor'
                assert session['scope'] == ['read']
                assert expected - 1000 <= session['expires'] <= expected + 1000

    @pytest.mark.describe('Exchange code for token')
    class TestExchangeCode:

        @pytest.mark.skip(reason=STRATEGY_CODE)
        @pytest.mark.it('creates a token with an exchange code')
        def test_creates_a_token_with_an_exchange_code(self):
            pass

        @pytest.mark.it('cannot exchange an invalid code')
        def test_cannot_exchange_an_invalid_code(self, tmp_path):
            admin_auth = {"tokens": [{"token": "1234", "user": "fred", "scope": "*"}]}
            with RedServer(tmp_path, settings={"adminAuth": admin_auth}) as server:
                res = server.post('/auth/token', {"code": "invalid"})
                assert res.status == 400
                assert res.json() == {"error": "Error: Invalid exchange code"}

        @pytest.mark.it('cannot exchange a code inherited from Object.prototype')
        def test_cannot_exchange_an_inherited_code(self, tmp_path):
            admin_auth = {"tokens": [{"token": "1234", "user": "fred", "scope": "*"}]}
            with RedServer(tmp_path, settings={"adminAuth": admin_auth}) as server:
                for code in ('__proto__', 'constructor'):
                    res = server.post('/auth/token', {"code": code})
                    assert res.status == 400
                    assert res.json() == {"error": "Error: Invalid exchange code"}

        @pytest.mark.skip(reason=STRATEGY_CODE)
        @pytest.mark.it('cannot exchange an expired code')
        def test_cannot_exchange_an_expired_code(self):
            pass

        @pytest.mark.skip(reason=STRATEGY_CODE)
        @pytest.mark.it('cannot exchange a code twice')
        def test_cannot_exchange_a_code_twice(self):
            pass

    @pytest.mark.describe('#revoke')
    class TestRevoke:

        @pytest.mark.it('revokes a token')
        def test_revokes_a_token(self, tmp_path):
            files = sessions_file({"1234": {"user": "fred", "scope": "*"}})
            with RedServer(tmp_path, settings={"adminAuth": ADMIN_AUTH}, files=files) as server:
                res = server.post('/auth/revoke', {"token": "1234"}, bearer('1234'))
                assert res.status == 200
                assert res.body == b''
                assert '1234' not in _sessions(server)
                assert server.get('/flows', bearer('1234')).status == 401

        @pytest.mark.it('notifies session expiry listeners when a token is revoked')
        def test_notifies_session_expiry_listeners(self, tmp_path):
            # The listener of the runtime closes the `/comms` connections of the session.
            files = sessions_file({"1234": {"user": "fred", "scope": "*"}})
            with RedServer(tmp_path, settings={"adminAuth": ADMIN_AUTH}, files=files) as server:
                with connect(server.ws_url(), open_timeout=3) as ws:
                    ws.send('{"auth":"1234"}')
                    assert ws.recv(timeout=3) == '{"auth":"ok"}'
                    assert server.post('/auth/revoke', {"token": "1234"}, bearer('1234')).status == 200
                    assert ws.recv(timeout=3) == '{"auth":"fail"}'
                    with pytest.raises(ConnectionClosed):
                        ws.recv(timeout=3)

        @pytest.mark.it('does not notify session expiry listeners for an unknown token')
        def test_does_not_notify_for_an_unknown_token(self, tmp_path):
            files = sessions_file({"1234": {"user": "fred", "scope": "*"}})
            with RedServer(tmp_path, settings={"adminAuth": ADMIN_AUTH}, files=files) as server:
                with connect(server.ws_url(), open_timeout=3) as ws:
                    ws.send('{"auth":"1234"}')
                    assert ws.recv(timeout=3) == '{"auth":"ok"}'
                    assert server.post('/auth/revoke', {"token": "5678"}, bearer('1234')).status == 200
                    with pytest.raises(TimeoutError):
                        ws.recv(timeout=0.5)


def test_read_only_keeps_the_sessions_in_memory(tmp_path):
    settings = {"adminAuth": ADMIN_AUTH, "readOnly": True}
    with RedServer(tmp_path, settings=settings) as server:
        res = login(server)
        assert res.status == 200
        assert server.get('/settings', bearer(res.json()['access_token'])).status == 200
        assert not (server.user_dir / '.sessions.json').exists()
