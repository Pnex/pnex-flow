"""Ported specs for the editor theme (`editor/theme.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/theme_spec.js` (v5.0.12).
The upstream spec reads `theme.context()` and `theme.settings()`. Here the server gives them as
`GET /theme` and as the `editorTheme` of `GET /settings`, from the `editorTheme` of its `[web]`
table. The default titles are the product name, `PNeX Flow` (D3). The built-in theme of PNeX Flow
has a light and a dark scheme, so its settings are not empty: they hold `schemes`.
"""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

PLUGINS = ("Theme plugins are Node.js modules that the runtime loads with `require`: PNeX Flow "
           "has no plugin loader (docs/architecture/palette.md)")


def _theme(server):
    res = server.get('/theme')
    assert res.status == 200
    return res.json()


def _settings(server):
    return server.get('/settings').json()['editorTheme']


@pytest.mark.describe('api/editor/theme')
class TestEditorTheme:

    @pytest.mark.it('applies the default theme')
    def test_applies_the_default_theme(self, tmp_path):
        with RedServer(tmp_path) as server:
            context = _theme(server)
            assert context['page']['title'] == 'PNeX Flow'
            assert context['page']['favicon'] == 'favicon.ico'
            assert context['page']['tabicon'] == {"icon": "red/images/node-red-icon-black.svg", "colour": "#8f0000"}
            assert context['header']['title'] == 'PNeX Flow'
            assert context['header']['image'] == 'red/images/node-red.svg'
            assert context['asset']['red'] == 'red/red.min.js'
            assert context['asset']['main'] == 'red/main.min.js'
            assert context['asset']['vendorMonaco'] == 'vendor/monaco/monaco-bootstrap.js'
            assert set(_settings(server)) == {'schemes', 'languages'}

    @pytest.mark.it('uses non-minified js files when in dev mode')
    def test_uses_non_minified_js_files_when_in_dev_mode(self, tmp_path):
        with RedServer(tmp_path, env={'NODE_ENV': 'development'}) as server:
            context = _theme(server)
            assert context['asset']['red'] == 'red/red.js'
            assert context['asset']['main'] == 'red/main.js'

    @pytest.mark.it('Does not add monaco bootstrap when ace selected')
    def test_does_not_add_monaco_bootstrap_when_ace_selected(self, tmp_path):
        with RedServer(tmp_path, settings={"editorTheme": {"codeEditor": {"lib": "ace"}}}) as server:
            assert _theme(server)['asset']['vendorMonaco'] == ''

    @pytest.mark.it('picks up custom theme')
    def test_picks_up_custom_theme(self, tmp_path):
        assets = tmp_path / 'assets'
        names = ['favicon', 'tabicon', 'file.css', 'script.js', 'image', 'deploy-image', 'login-image']
        for name in names:
            (assets / name).parent.mkdir(parents=True, exist_ok=True)
            (assets / name).write_text(f'content of {name}')
        theme = {
            "page": {
                "title": "Test Page Title",
                "favicon": str(assets / 'favicon'),
                "tabicon": {"icon": str(assets / 'tabicon'), "colour": "#8f008f"},
                "css": [str(assets / 'file.css')],
                "scripts": str(assets / 'script.js'),
            },
            "header": {"title": "Test Header Title", "url": "https://nodered.org", "image": str(assets / 'image')},
            "deployButton": {"type": "simple", "label": "Save", "icon": str(assets / 'deploy-image')},
            "menu": {
                "menu-item-import-library": False,
                "menu-item-export-library": False,
                "menu-item-keyboard-shortcuts": False,
                "menu-item-help": {"label": "Alternative Help Link Text", "url": "http://example.com"},
            },
            "userMenu": False,
            "login": {"image": str(assets / 'login-image')},
            "palette": {
                "editable": True,
                "catalogues": ['https://catalogue.nodered.org/catalogue.json'],
                "theme": [{"category": ".*", "type": ".*", "color": "#f0f"}],
            },
            "projects": {"enabled": False},
        }
        with RedServer(tmp_path / 'user', settings={"editorTheme": theme}) as server:
            context = _theme(server)
            assert context['page']['title'] == 'Test Page Title'
            assert context['page']['favicon'] == 'theme/favicon/favicon'
            assert context['page']['tabicon'] == {"icon": "theme/tabicon/tabicon", "colour": "#8f008f"}
            assert context['header']['title'] == 'Test Header Title'
            assert context['header']['url'] == 'https://nodered.org'
            assert context['header']['image'] == 'theme/header/image'
            assert context['page']['css'] == ['theme/css/file.css']
            assert context['page']['scripts'] == ['theme/scripts/script.js']
            assert context['login']['image'] == 'theme/login/login-image'

            settings = _settings(server)
            assert settings['deployButton'] == {"type": "simple", "label": "Save", "icon": "theme/deploy/deploy-image"}
            assert settings['userMenu'] is False
            assert settings['menu'] == theme['menu']
            assert settings['palette'] == theme['palette']
            assert settings['projects'] == {"enabled": False}

            # The theme files are served under `/theme`.
            res = server.get('/theme/css/file.css')
            assert res.status == 200
            assert res.headers['content-type'].startswith('text/css')
            assert res.text == 'content of file.css'
            assert server.get('/theme/css/other.css').status == 404

    @pytest.mark.it('picks up backwards compatible tabicon setting')
    def test_picks_up_backwards_compatible_tabicon_setting(self, tmp_path):
        (tmp_path / 'tabicon').write_text('icon')
        settings = {"editorTheme": {"page": {"tabicon": str(tmp_path / 'tabicon')}}}
        with RedServer(tmp_path / 'user', settings=settings) as server:
            # The legacy format cannot set the colour: it stays the default one.
            assert _theme(server)['page']['tabicon'] == {"icon": "theme/tabicon/tabicon", "colour": "#8f0000"}

    @pytest.mark.it('test explicit userMenu set to true in theme setting')
    def test_explicit_user_menu_set_to_true(self, tmp_path):
        with RedServer(tmp_path, settings={"editorTheme": {"userMenu": True}}) as server:
            assert _settings(server)['userMenu'] is True

    @pytest.mark.skip(reason=PLUGINS)
    @pytest.mark.it('includes list of plugin themes')
    def test_includes_list_of_plugin_themes(self):
        pass

    @pytest.mark.skip(reason=PLUGINS)
    @pytest.mark.it('includes theme plugin settings')
    def test_includes_theme_plugin_settings(self):
        pass

    @pytest.mark.skip(reason=PLUGINS)
    @pytest.mark.it('surfaces theme plugin schemes when both light and dark are declared')
    def test_surfaces_theme_plugin_schemes(self):
        pass

    @pytest.mark.skip(reason=PLUGINS)
    @pytest.mark.it('surfaces a single declared scheme')
    def test_surfaces_a_single_declared_scheme(self):
        pass

    @pytest.mark.skip(reason=PLUGINS)
    @pytest.mark.it('filters invalid entries from theme plugin schemes')
    def test_filters_invalid_entries_from_theme_plugin_schemes(self):
        pass

    @pytest.mark.skip(reason=PLUGINS)
    @pytest.mark.it('omits schemes when the plugin declares none')
    def test_omits_schemes_when_the_plugin_declares_none(self):
        pass

    @pytest.mark.skip(reason=PLUGINS)
    @pytest.mark.it('omits schemes when all declared entries are invalid')
    def test_omits_schemes_when_all_declared_entries_are_invalid(self):
        pass

    @pytest.mark.skip(reason=PLUGINS)
    @pytest.mark.it('omits schemes when the property is not an array')
    def test_omits_schemes_when_the_property_is_not_an_array(self):
        pass
