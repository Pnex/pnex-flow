"""Ported specs for the settings route of the admin API (`admin/settings.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/admin/settings_spec.js` (v5.0.10).
The upstream spec stubs the runtime settings and the theme settings. Here the server builds them
from the `[web]` table: the `editorTheme` of the answer is the settings of the theme
(`editor/theme.js`) with the editor languages.
"""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)


@pytest.mark.describe('api/editor/settings')
class TestAdminSettings:

    @pytest.mark.it('returns the runtime settings')
    def test_returns_the_runtime_settings(self, tmp_path):
        settings = {"httpNodeRoot": "/api", "editorTheme": {"projects": {"enabled": False},
                                                           "palette": {"categories": ["a", "b"]}}}
        with RedServer(tmp_path, settings=settings) as server:
            res = server.get('/settings')
            assert res.status == 200
            body = res.json()
            assert body['httpNodeRoot'] == '/api/'
            assert body['version'] == '5.0.10'
            assert body['context'] == {"default": "memory", "stores": ["memory"]}
            theme = body['editorTheme']
            assert theme['projects'] == {"enabled": False}
            # Upstream turns the array of categories into `{order}`.
            assert theme["palette"] == {"categories": {"order": ["a", "b"]}}
            assert 'en-US' in theme['languages']

    @pytest.mark.it('returns the runtime settings - disableEditor true')
    def test_returns_the_runtime_settings_disable_editor_true(self, tmp_path):
        with RedServer(tmp_path, settings={"disableEditor": True}) as server:
            res = server.get('/settings')
            assert res.status == 200
            body = res.json()
            assert body['httpNodeRoot'] == '/'
            assert body['version'] == '5.0.10'
            # no editorTheme if disabledEditor true
            assert 'editorTheme' not in body
