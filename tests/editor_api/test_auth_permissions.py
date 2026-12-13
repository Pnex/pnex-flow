"""Ported specs for the permissions of the admin API (`auth/permissions.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/auth/permissions_spec.js` (v5.0.10).
The upstream spec calls `hasPermission(scope, permission)`. Here each user has the scope of the
spec, and the server checks it: on a route (`needsPermission`, one permission) or on the scope
that a login asks for (`POST /auth/token`, an array of permissions).
"""

import pytest

from tests.editor_api import RedServer, bearer, credentials, login

pytestmark = pytest.mark.timeout(60)

USERS = [("none", []), ("all", "*"), ("all-list", ["*"]), ("read", ["read"]), ("star-read", ["*.read"]),
         ("foo", "settings.read"), ("scoped", ["flows.read", "nodes.write"]), ("read-text", "read")]


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('permissions'), settings={"adminAuth": credentials(*USERS)}) as srv:
        yield srv


def _token(server, user, scope=''):
    res = login(server, user, scope=scope)
    assert res.status == 200, res.text
    return bearer(res.json()['access_token'])


def _can_read(server, headers):
    """`GET /flows` needs `flows.read`."""
    return server.get('/flows', headers).status == 200


def _can_write(server, headers):
    """`POST /settings/user` needs `settings.write`."""
    return server.post('/settings/user', {"x": 1}, headers).status == 204


@pytest.mark.describe('api/auth/permissions')
class TestAuthPermissions:

    @pytest.mark.describe('hasPermission')
    class TestHasPermission:

        @pytest.mark.it('a user with no permissions')
        def test_a_user_with_no_permissions(self, server):
            headers = _token(server, 'none')
            assert server.get('/flows', headers).status == 401
            assert server.get('/settings', headers).status == 401

        @pytest.mark.it('a user with global permissions')
        def test_a_user_with_global_permissions(self, server):
            assert _can_read(server, _token(server, 'all'))
            assert _can_write(server, _token(server, 'all-list'))

        @pytest.mark.it('a user with read permissions')
        def test_a_user_with_read_permissions(self, server):
            for user in ('read', 'star-read'):
                headers = _token(server, user)
                assert _can_read(server, headers)
                assert server.get('/settings', headers).status == 200
                assert not _can_write(server, headers)
                assert server.post('/flows', [], headers).status == 401

        @pytest.mark.it('a user with foo permissions')
        def test_a_user_with_foo_permissions(self, server):
            headers = _token(server, 'foo')
            assert server.get('/settings', headers).status == 200
            assert server.get('/flows', headers).status == 401

        @pytest.mark.it('an array of permissions')
        def test_an_array_of_permissions(self, server):
            assert login(server, 'all-list', scope='foo.read foo.write').status == 200
            assert login(server, 'read-text', scope='foo.read foo.write').status == 403
            assert login(server, 'read-text', scope='foo.read bar.read').status == 200
            assert login(server, 'scoped', scope='flows.read').status == 200
            assert login(server, 'scoped', scope='flows.write').status == 403
            assert login(server, 'scoped', scope='flows.read nodes.write').status == 200
            assert login(server, 'scoped', scope='nodes.write').status == 200

        @pytest.mark.it('permits an empty permission')
        def test_permits_an_empty_permission(self, server):
            # `POST /auth/revoke` needs the empty permission: any user can log out.
            for user in ('all', 'read-text'):
                headers = _token(server, user)
                assert server.post('/auth/revoke', {"token": "unknown"}, headers).status == 200
