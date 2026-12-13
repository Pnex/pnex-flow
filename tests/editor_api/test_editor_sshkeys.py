"""Ported specs for the SSH key routes of the editor (`editor/sshkeys.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/sshkeys_spec.js`
(v5.0.10). The upstream spec stubs `runtime.settings`. Here the server runs with Projects enabled
and keeps the keys in `<userDir>/projects/.sshkeys`, as upstream does: `ssh-keygen` makes them.
`HOME` is a temporary directory, so the keys of `~/.ssh` do not show.

The errors come from real cases: a `.sshkeys` file that is not a directory (a coded error), a key
that exists (`key_exists`), a key that is missing (`ENOENT`), a name that is not valid
(`invalid_key_name`). Without Projects the routes fail with an uncoded error, as upstream does
(`runtime.storage.projects` is not set).
"""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

PROJECTS = {"editorTheme": {"projects": {"enabled": True}}}


def _server(tmp_path, projects=True):
    home = tmp_path / 'home'
    home.mkdir(exist_ok=True)
    return RedServer(tmp_path / 'user', settings=PROJECTS if projects else {}, env={'HOME': str(home)})


@pytest.fixture
def server(tmp_path):
    with _server(tmp_path) as srv:
        yield srv


@pytest.fixture
def disabled(tmp_path):
    with _server(tmp_path, projects=False) as srv:
        yield srv


def _unexpected(res):
    assert res.status == 400
    body = res.json()
    assert body['code'] == 'unexpected_error'
    assert body['message']


@pytest.mark.describe('api/editor/sshkeys')
class TestEditorSshKeys:

    @pytest.mark.it('GET /settings/user/keys --- return empty list')
    def test_get_keys_empty(self, server):
        res = server.get('/settings/user/keys')
        assert res.status == 200
        assert res.json()['keys'] == []

    @pytest.mark.it('GET /settings/user/keys --- return normal list')
    def test_get_keys_list(self, server):
        for name in ['test_key01', 'test_key02']:
            assert server.post('/settings/user/keys', {"name": name}).status == 200
        res = server.get('/settings/user/keys')
        assert res.status == 200
        assert res.json()['keys'] == [{"name": "test_key01"}, {"name": "test_key02"}]

    @pytest.mark.it('GET /settings/user/keys --- return Error')
    def test_get_keys_error(self, server):
        keys = server.user_dir / 'projects' / '.sshkeys'
        keys.rmdir()
        keys.write_text('not a directory')
        res = server.get('/settings/user/keys')
        assert res.status == 400
        assert res.json()['code'] == 'ENOTDIR'
        assert res.json()['message']

    @pytest.mark.it('GET /settings/user/keys/<key_file_name> --- return 404')
    def test_get_key_404(self, server):
        assert server.get('/settings/user/keys/NOT_REAL').status == 404

    @pytest.mark.it('GET /settings/user/keys --- return Unexpected Error')
    def test_get_keys_unexpected(self, disabled):
        _unexpected(disabled.get('/settings/user/keys'))

    @pytest.mark.it('GET /settings/user/keys/<key_file_name> --- return content')
    def test_get_key_content(self, server):
        assert server.post('/settings/user/keys', {"name": "test_key"}).status == 200
        content = (server.user_dir / 'projects' / '.sshkeys' / '__default_test_key.pub').read_text()
        res = server.get('/settings/user/keys/test_key')
        assert res.status == 200
        assert res.json() == {"publickey": content}

    @pytest.mark.it('GET /settings/user/keys/<key_file_name> --- return Error')
    def test_get_key_error(self, server):
        res = server.get('/settings/user/keys/test%20key')
        assert res.status == 400
        assert res.json()['code'] == 'invalid_key_name'
        assert res.json()['message']

    @pytest.mark.it('GET /settings/user/keys/<key_file_name> --- return Unexpected Error')
    def test_get_key_unexpected(self, disabled):
        _unexpected(disabled.get('/settings/user/keys/test_key'))

    @pytest.mark.it('POST /settings/user/keys --- success')
    def test_post_key_success(self, server):
        res = server.post('/settings/user/keys', {"name": "test_key"})
        assert res.status == 200
        assert res.json() == {"name": "test_key"}
        private = server.user_dir / 'projects' / '.sshkeys' / '__default_test_key'
        assert private.exists()
        assert private.stat().st_mode & 0o777 == 0o600

    @pytest.mark.it('POST /settings/user/keys --- return Error')
    def test_post_key_error(self, server):
        assert server.post('/settings/user/keys', {"name": "test_key"}).status == 200
        res = server.post('/settings/user/keys', {"name": "test_key"})
        assert res.status == 400
        assert res.json()['code'] == 'key_exists'
        assert res.json()['message']

    @pytest.mark.it('POST /settings/user/keys --- return Unexpected error')
    def test_post_key_unexpected(self, disabled):
        _unexpected(disabled.post('/settings/user/keys', {"name": "test_key"}))

    @pytest.mark.it('DELETE /settings/user/keys/<key_file_name> --- success')
    def test_delete_key_success(self, server):
        assert server.post('/settings/user/keys', {"name": "test_key"}).status == 200
        res = server.delete('/settings/user/keys/test_key')
        assert res.status == 204
        assert res.body == b''
        assert server.get('/settings/user/keys').json()['keys'] == []

    @pytest.mark.it('DELETE /settings/user/keys/<key_file_name> --- return Error')
    def test_delete_key_error(self, server):
        res = server.delete('/settings/user/keys/test_key')
        assert res.status == 400
        assert res.json()['code'] == 'ENOENT'
        assert res.json()['message']

    @pytest.mark.it('DELETE /settings/user/keys/<key_file_name> --- return Unexpected Error')
    def test_delete_key_unexpected(self, disabled):
        _unexpected(disabled.delete('/settings/user/keys/test_key'))
