"""Ported specs for the user settings routes of the editor (`editor/settings.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/settings_spec.js`
(v5.0.10). The upstream spec stubs `runtime.settings`. Here the server keeps the settings of the
user in `<userDir>/.config.users.json`, as upstream does. Without `adminAuth` the user is the
anonymous user `_`.
"""

import json

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)


@pytest.fixture
def server(tmp_path):
    files = {'.config.users.json': json.dumps({"_": {"c": 3, "d": 4}})}
    with RedServer(tmp_path, files=files) as srv:
        yield srv


@pytest.mark.describe('api/editor/settings')
class TestEditorSettings:

    @pytest.mark.it('returns the user settings')
    def test_returns_the_user_settings(self, server):
        res = server.get('/settings/user')
        assert res.status == 200
        assert res.json() == {"c": 3, "d": 4}

    @pytest.mark.it('updates the user settings')
    def test_updates_the_user_settings(self, server):
        res = server.post('/settings/user', {"e": 4, "f": 5})
        assert res.status == 204
        assert server.get('/settings/user').json() == {"c": 3, "d": 4, "e": 4, "f": 5}
        saved = json.loads((server.user_dir / '.config.users.json').read_text())
        assert saved == {"_": {"c": 3, "d": 4, "e": 4, "f": 5}}
