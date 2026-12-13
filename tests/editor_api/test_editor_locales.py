"""Ported specs for the message catalogs of the editor (`editor/locales.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/locales_spec.js` (v5.0.10).
The upstream spec stubs `i18n` to echo the namespace and the language. Here the server answers
with the real catalogs of the editor, built from the Node-RED locales.
"""

import json

import pytest

from tests.editor_api import REPO_ROOT, RedServer

pytestmark = pytest.mark.timeout(60)

LOCALES = REPO_ROOT / 'target' / 'ui_static' / 'locales'


def _catalog(lang, name):
    return json.loads((LOCALES / lang / name).read_text())


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('locales')) as srv:
        yield srv


@pytest.mark.describe('api/editor/locales')
class TestEditorLocales:

    @pytest.mark.describe('get named resource catalog')
    class TestGetNamedResourceCatalog:

        @pytest.mark.it('returns with default language')
        def test_returns_with_default_language(self, server):
            res = server.get('/locales/editor')
            assert res.status == 200
            assert res.json() == _catalog('en-US', 'editor.json')

        @pytest.mark.it('returns with selected language')
        def test_returns_with_selected_language(self, server):
            res = server.get('/locales/editor.json?lng=fr')
            assert res.status == 200
            assert res.json() == _catalog('fr', 'editor.json')
            # A language that is not valid gives an empty catalog.
            for lang in ['fr%2F..', 'fr%3D', 'fr-FR-x', '*', 'constructor']:
                assert server.get(f'/locales/editor?lng={lang}').json() == {}

        @pytest.mark.it('returns for locale defined only with primary tag ')
        def test_returns_for_locale_defined_only_with_primary_tag(self, server):
            # returns `ja` instead of `ja-JP`
            res = server.get('/locales/editor?lng=ja-JP')
            assert res.status == 200
            assert res.json() == _catalog('ja', 'editor.json')
