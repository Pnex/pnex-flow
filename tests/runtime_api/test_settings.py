"""Ported specs for the settings part of the runtime API (`api/settings.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/settings_spec.js` (v5.0.12).
The upstream spec gives `getRuntimeSettings` and the user settings functions stubbed runtime
parts. Here the real server answers `GET /settings`, `GET` and `POST /settings/user`, with the
`[web]` table as the settings file, `.config.users.json` as the stored user settings and the users
of `adminAuth` as the users of the requests. The node settings of the spec (`testNodeSetting`)
are the ones that the core nodes register: `functionExternalModules`, `functionTimeout` and
`tlsConfigDisableLocalFiles`.
"""

import json
import re

import pytest

from tests.editor_api import PASSWORD_HASH, RedServer, bearer, credentials, login

pytestmark = pytest.mark.timeout(60)

SETTINGS = {"foo": 123, "httpNodeRoot": "testHttpNodeRoot", "paletteCategories": ["red", "blue", "green"]}
NICK = {"username": "nick", "password": PASSWORD_HASH, "permissions": "*", "image": "http://example.com",
        "private": "secret"}
USERS = {"_": {"abc": 123}, "nick": {"abc": 456}}


def _users_file(users=USERS):
    return {'.config.users.json': json.dumps(users)}


def _stored(server):
    return json.loads((server.user_dir / '.config.users.json').read_text())


def _token(server, username='nick'):
    res = login(server, username)
    assert res.status == 200, res.text
    return res.json()['access_token']


@pytest.mark.describe('runtime-api/settings')
class TestRuntimeApiSettings:

    @pytest.mark.describe('getRuntimeSettings')
    class TestGetRuntimeSettings:

        @pytest.mark.it('gets the runtime settings')
        def test_gets_the_runtime_settings(self, tmp_path):
            with RedServer(tmp_path, settings=SETTINGS) as server:
                result = server.get('/settings').json()
            assert result['httpNodeRoot'] == '/testHttpNodeRoot/'
            assert re.match(r'^\d+\.\d+\.\d+', result['version'])
            assert result['paletteCategories'] == ["red", "blue", "green"]
            assert [lib['id'] for lib in result['libraries']] == ['local', 'examples']
            # The settings that the nodes register (`exportNodeSettings`).
            assert result['functionExternalModules'] is False
            assert result['functionTimeout'] == 0
            assert result['tlsConfigDisableLocalFiles'] is False
            assert 'debugMaxLength' not in result
            assert 'telemetryLocked' not in result
            assert 'foo' not in result
            assert result['flowEncryptionType'] == 'system'
            assert 'user' not in result
            assert result['externalModules'] == {"palette": {"allowInstall": False, "allowUpload": False}}

        @pytest.mark.it('gets the filtered user settings')
        def test_gets_the_filtered_user_settings(self, tmp_path):
            with RedServer(tmp_path, settings={**SETTINGS, "adminAuth": credentials(NICK)}) as server:
                result = server.get('/settings', bearer(_token(server))).json()
            assert result['user']['username'] == 'nick'
            assert result['user']['permissions'] == '*'
            assert result['user']['image'] == 'http://example.com'
            assert 'private' not in result['user']

        @pytest.mark.it('gets the filtered settings when editor disabled ')
        def test_gets_the_filtered_settings_when_editor_disabled(self, tmp_path):
            settings = {**SETTINGS, "disableEditor": True, "adminAuth": credentials(NICK)}
            with RedServer(tmp_path, settings=settings) as server:
                result = server.get('/settings', bearer(_token(server))).json()
            assert result['user']['username'] == 'nick'
            assert result['user']['permissions'] == '*'
            assert result['user']['image'] == 'http://example.com'
            assert 'private' not in result['user']
            # Filtered out when disableEditor is true
            for name in ('paletteCategories', 'functionTimeout', 'foo', 'flowEncryptionType', 'project', 'git'):
                assert name not in result

    @pytest.mark.describe('getUserSettings')
    class TestGetUserSettings:

        @pytest.mark.it('returns default user settings')
        def test_returns_default_user_settings(self, tmp_path):
            with RedServer(tmp_path, files=_users_file()) as server:
                assert server.get('/settings/user').json() == {"abc": 123}

        @pytest.mark.it('returns default user settings for anonymous')
        def test_returns_default_user_settings_for_anonymous(self, tmp_path):
            auth = credentials(NICK, default={"permissions": "*"})
            with RedServer(tmp_path, settings={"adminAuth": auth}, files=_users_file()) as server:
                assert server.get('/settings/user').json() == {"abc": 123}

        @pytest.mark.it('returns user settings')
        def test_returns_user_settings(self, tmp_path):
            with RedServer(tmp_path, settings={"adminAuth": credentials(NICK)}, files=_users_file()) as server:
                assert server.get('/settings/user', bearer(_token(server))).json() == {"abc": 456}

    @pytest.mark.describe('updateUserSettings')
    class TestUpdateUserSettings:

        @pytest.mark.it('sets default user settings')
        def test_sets_default_user_settings(self, tmp_path):
            with RedServer(tmp_path, files=_users_file()) as server:
                assert server.post('/settings/user', {"abc": 789}).status == 204
                assert _stored(server)['_']['abc'] == 789

        @pytest.mark.it('merges user settings')
        def test_merges_user_settings(self, tmp_path):
            with RedServer(tmp_path, files=_users_file()) as server:
                assert server.post('/settings/user', {"def": 789}).status == 204
                assert _stored(server)['_'] == {"abc": 123, "def": 789}

        @pytest.mark.it('sets default user settings for anonymous user')
        def test_sets_default_user_settings_for_anonymous_user(self, tmp_path):
            auth = credentials(NICK, default={"permissions": "*"})
            with RedServer(tmp_path, settings={"adminAuth": auth}, files=_users_file()) as server:
                assert server.post('/settings/user', {"def": 789}).status == 204
                assert _stored(server)['_'] == {"abc": 123, "def": 789}

        @pytest.mark.it('sets named user settings')
        def test_sets_named_user_settings(self, tmp_path):
            with RedServer(tmp_path, settings={"adminAuth": credentials(NICK)}, files=_users_file()) as server:
                assert server.post('/settings/user', {"def": 789}, bearer(_token(server))).status == 204
                assert _stored(server)['nick'] == {"abc": 456, "def": 789}
                assert _stored(server)['_'] == {"abc": 123}

        @pytest.mark.it('rejects with suitable error')
        def test_rejects_with_suitable_error(self, tmp_path):
            with RedServer(tmp_path, files=_users_file()) as server:
                # The storage cannot write the file: its temporary file is a directory.
                (server.user_dir / '.config.users.json.$$$').mkdir()
                res = server.post('/settings/user', {"def": 789})
                assert res.status == 400
                assert _stored(server) == USERS

        @pytest.mark.it('rejects with suitable error - thrown')
        def test_rejects_with_suitable_error_thrown(self, tmp_path):
            # The global settings cannot be read: the settings are not available.
            files = {**_users_file(), '.config.runtime.json': '[ not json'}
            with RedServer(tmp_path, files=files) as server:
                res = server.post('/settings/user', {"def": 789})
                assert res.status == 400
                assert res.json()['message'] == 'Settings not available'
                assert _stored(server) == USERS


# --- Projects: the project fields of `getRuntimeSettings` and the SSH keys of the users ---
#
# The server runs with Projects enabled. `HOME` is a temporary directory with a git user, so the
# global git user is known and the keys of `~/.ssh` do not show. The keys of a user are the files
# `<userDir>/projects/.sshkeys/<user>_<name>`: `__default` is the user without a name.

PROJECTS = {"editorTheme": {"projects": {"enabled": True}}}
GIT_USER = {"name": "foo", "email": "foo@example.com"}


def _projects_server(tmp_path, settings=None, **kwargs):
    home = tmp_path / 'home'
    home.mkdir(exist_ok=True)
    (home / '.gitconfig').write_text('[user]\n\tname = foo\n\temail = foo@example.com\n'
                                     '[init]\n\tdefaultBranch = main\n')
    env = {'HOME': str(home), 'GIT_CONFIG_NOSYSTEM': '1'}
    return RedServer(tmp_path / 'user', settings={**PROJECTS, **(settings or {})}, env=env, **kwargs)


def _key_files(server):
    keys = server.user_dir / 'projects' / '.sshkeys'
    return sorted(p.name for p in keys.iterdir())


def _anonymous():
    return {"adminAuth": credentials(NICK, default={"permissions": "*"})}


def _nick():
    return {"adminAuth": credentials(NICK)}


@pytest.mark.describe('runtime-api/settings')
class TestRuntimeApiSettingsProjects:

    @pytest.mark.describe('getRuntimeSettings')
    class TestGetRuntimeSettings:

        @pytest.mark.it('includes project settings if projects available')
        def test_includes_project_settings(self, tmp_path):
            with _projects_server(tmp_path) as server:
                res = server.post('/projects', {"name": "p1", "files": {"flow": "flow.json"},
                                                "credentialSecret": False})
                assert res.status == 200
                result = server.get('/settings').json()
            assert result['project']['name'] == 'p1'
            # The remotes of `git` can hold a token.
            assert 'git' not in result['project']
            assert 'credentialSecret' not in result['project']
            assert 'files' not in result
            assert result['git'] == {"globalUser": GIT_USER}

        @pytest.mark.it('includes existing files details if projects enabled but no active project and files exist')
        def test_includes_files(self, tmp_path):
            with _projects_server(tmp_path) as server:
                result = server.get('/settings').json()
            assert 'project' not in result
            assert result['files'] == {"flow": "flows.json", "credentials": "flows_cred.json"}
            assert result['git'] == {"globalUser": GIT_USER}

        @pytest.mark.it('does not include file details if projects enabled but no active project and files do not exist')
        def test_no_files(self, tmp_path):
            server = _projects_server(tmp_path)
            # An empty flows file is a missing one (upstream `readFile` gives `null`).
            (server.user_dir / 'flows.json').write_text('')
            with server:
                result = server.get('/settings').json()
            assert 'project' not in result
            assert 'files' not in result
            assert result['git'] == {"globalUser": GIT_USER}

    @pytest.mark.describe('getUserKeys')
    class TestGetUserKeys:

        @pytest.mark.it('returns the default users keys')
        def test_default(self, tmp_path):
            with _projects_server(tmp_path) as server:
                (server.user_dir / 'projects' / '.sshkeys' / '__default_k1').write_text('private')
                (server.user_dir / 'projects' / '.sshkeys' / '__default_k1.pub').write_text('public')
                (server.user_dir / 'projects' / '.sshkeys' / 'nick_k2').write_text('private')
                (server.user_dir / 'projects' / '.sshkeys' / 'nick_k2.pub').write_text('public')
                assert server.get('/settings/user/keys').json() == {"keys": [{"name": "k1"}]}

        @pytest.mark.it('returns the default users keys for anonymous')
        def test_default_anonymous(self, tmp_path):
            with _projects_server(tmp_path, _anonymous()) as server:
                (server.user_dir / 'projects' / '.sshkeys' / '__default_k1').write_text('private')
                (server.user_dir / 'projects' / '.sshkeys' / '__default_k1.pub').write_text('public')
                assert server.get('/settings/user/keys').json() == {"keys": [{"name": "k1"}]}

        @pytest.mark.it('returns the users keys')
        def test_user(self, tmp_path):
            with _projects_server(tmp_path, _nick()) as server:
                (server.user_dir / 'projects' / '.sshkeys' / '__default_k1').write_text('private')
                (server.user_dir / 'projects' / '.sshkeys' / '__default_k1.pub').write_text('public')
                (server.user_dir / 'projects' / '.sshkeys' / 'nick_k2').write_text('private')
                (server.user_dir / 'projects' / '.sshkeys' / 'nick_k2.pub').write_text('public')
                res = server.get('/settings/user/keys', bearer(_token(server)))
                assert res.json() == {"keys": [{"name": "k2"}]}

        @pytest.mark.it('rejects with suitable error')
        def test_rejects(self, tmp_path):
            with _projects_server(tmp_path) as server:
                keys = server.user_dir / 'projects' / '.sshkeys'
                keys.rmdir()
                keys.write_text('not a directory')
                assert server.get('/settings/user/keys').status == 400

    @pytest.mark.describe('getUserKey')
    class TestGetUserKey:

        @pytest.mark.it('returns the default user key')
        def test_default(self, tmp_path):
            with _projects_server(tmp_path) as server:
                (server.user_dir / 'projects' / '.sshkeys' / '__default_keyid').write_text('private')
                (server.user_dir / 'projects' / '.sshkeys' / '__default_keyid.pub').write_text('default key')
                assert server.get('/settings/user/keys/keyid').json() == {"publickey": "default key"}

        @pytest.mark.it('returns the default user key - anonymous')
        def test_default_anonymous(self, tmp_path):
            with _projects_server(tmp_path, _anonymous()) as server:
                (server.user_dir / 'projects' / '.sshkeys' / '__default_keyid').write_text('private')
                (server.user_dir / 'projects' / '.sshkeys' / '__default_keyid.pub').write_text('default key')
                assert server.get('/settings/user/keys/keyid').json() == {"publickey": "default key"}

        @pytest.mark.it('returns the user key')
        def test_user(self, tmp_path):
            with _projects_server(tmp_path, _nick()) as server:
                (server.user_dir / 'projects' / '.sshkeys' / '__default_keyid').write_text('private')
                (server.user_dir / 'projects' / '.sshkeys' / '__default_keyid.pub').write_text('default key')
                (server.user_dir / 'projects' / '.sshkeys' / 'nick_keyid').write_text('private')
                (server.user_dir / 'projects' / '.sshkeys' / 'nick_keyid.pub').write_text('nick key')
                res = server.get('/settings/user/keys/keyid', bearer(_token(server)))
                assert res.json() == {"publickey": "nick key"}

        @pytest.mark.it('404s for unknown key')
        def test_404(self, tmp_path):
            with _projects_server(tmp_path) as server:
                res = server.get('/settings/user/keys/keyid')
                assert res.status == 404
                assert res.json()['code'] == 'not_found'

        @pytest.mark.it('rejects with suitable error')
        def test_rejects(self, tmp_path):
            with _projects_server(tmp_path) as server:
                assert server.get('/settings/user/keys/key%20id').status == 400

    @pytest.mark.describe('generateUserKey')
    class TestGenerateUserKey:

        @pytest.mark.it('generates for the default user')
        def test_default(self, tmp_path):
            with _projects_server(tmp_path) as server:
                assert server.post('/settings/user/keys', {"name": "keyid"}).json() == {"name": "keyid"}
                assert _key_files(server) == ['__default_keyid', '__default_keyid.pub']

        @pytest.mark.it('generates for the default user - anonymous')
        def test_default_anonymous(self, tmp_path):
            with _projects_server(tmp_path, _anonymous()) as server:
                assert server.post('/settings/user/keys', {"name": "keyid"}).json() == {"name": "keyid"}
                assert _key_files(server) == ['__default_keyid', '__default_keyid.pub']

        @pytest.mark.it('generates for the user')
        def test_user(self, tmp_path):
            with _projects_server(tmp_path, _nick()) as server:
                res = server.post('/settings/user/keys', {"name": "keyid"}, bearer(_token(server)))
                assert res.json() == {"name": "keyid"}
                assert _key_files(server) == ['nick_keyid', 'nick_keyid.pub']

        @pytest.mark.it('rejects with suitable error')
        def test_rejects(self, tmp_path):
            with _projects_server(tmp_path) as server:
                res = server.post('/settings/user/keys', {"name": "keyid", "size": 512})
                assert res.status == 400
                assert res.json()['code'] == 'key_length_too_short'

    @pytest.mark.describe('removeUserKey')
    class TestRemoveUserKey:

        @pytest.mark.it('removes for the default user')
        def test_default(self, tmp_path):
            with _projects_server(tmp_path) as server:
                server.post('/settings/user/keys', {"name": "keyid"})
                assert server.delete('/settings/user/keys/keyid').status == 204
                assert _key_files(server) == []

        @pytest.mark.it('removes for the default user key - anonymous')
        def test_default_anonymous(self, tmp_path):
            with _projects_server(tmp_path, _anonymous()) as server:
                server.post('/settings/user/keys', {"name": "keyid"})
                assert server.delete('/settings/user/keys/keyid').status == 204
                assert _key_files(server) == []

        @pytest.mark.it('returns the user key')
        def test_user(self, tmp_path):
            with _projects_server(tmp_path, _nick()) as server:
                token = bearer(_token(server))
                server.post('/settings/user/keys', {"name": "keyid"}, token)
                (server.user_dir / 'projects' / '.sshkeys' / '__default_keyid').write_text('private')
                assert server.delete('/settings/user/keys/keyid', token).status == 204
                assert _key_files(server) == ['__default_keyid']

        @pytest.mark.it('rejects with suitable error')
        def test_rejects(self, tmp_path):
            with _projects_server(tmp_path) as server:
                assert server.delete('/settings/user/keys/keyid').status == 400
