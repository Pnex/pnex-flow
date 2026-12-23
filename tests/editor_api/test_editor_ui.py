"""Ported specs for the editor UI handlers (`editor/ui.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/ui_spec.js` (v5.0.12).
The upstream spec mounts each handler alone with stubbed `runtime.nodes`. Here the real server
serves them: the slash handler guards the editor page under `httpAdminRoot`, the icons are the
icons of the node modules, and a module resource is a file of the `resources` directory of a
registered module. The page title is the product name, `PNeX Flow` (D3).
"""

import pytest

from tests.editor_api import REPO_ROOT, RedServer

pytestmark = pytest.mark.timeout(60)

STATIC = REPO_ROOT / 'target' / 'ui_static'


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    static_files = {'nodes/node-red-node-cbor/resources/a/path/text.txt': 'Some text data'}
    with RedServer(tmp_path_factory.mktemp('ui'), static_files=static_files) as srv:
        yield srv


@pytest.fixture(scope='module')
def rooted(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('ui-root'), settings={"httpAdminRoot": "/foo"}) as srv:
        yield srv


@pytest.mark.describe('api/editor/ui')
class TestEditorUi:

    @pytest.mark.describe('slash handler')
    class TestSlashHandler:

        @pytest.mark.it('redirects if the path does not end in a slash')
        def test_redirects_without_slash(self, rooted):
            res = rooted.get('/foo')
            assert res.status == 301
            assert res.headers['location'] == '/foo/'

        @pytest.mark.it('redirects if the path, with query string, does not end in a slash')
        def test_redirects_with_query_string(self, rooted):
            res = rooted.get('/foo?abc=def')
            assert res.status == 301
            assert res.headers['location'] == '/foo/?abc=def'

        @pytest.mark.it('does not redirect if the path ends in a slash')
        def test_does_not_redirect_with_slash(self, rooted):
            assert rooted.get('/foo/?editor').status == 200

    @pytest.mark.describe('icon handler')
    class TestIconHandler:

        @pytest.mark.it('returns the requested icon')
        def test_returns_the_requested_icon(self, server):
            res = server.get('/icons/node-red/inject.svg')
            assert res.status == 200
            assert res.headers['content-type'].startswith('image/svg+xml')
            assert res.body == (STATIC / 'icons/node-red/inject.svg').read_bytes()

        @pytest.mark.it('returns the default icon for invalid paths')
        def test_returns_the_default_icon_for_invalid_paths(self, server):
            res = server.get('/icons/module/unreal.png')
            assert res.status == 200
            assert res.headers['content-type'].startswith('image/svg')
            assert res.body == (STATIC / 'red/images/icons/arrow-in.svg').read_bytes()

    @pytest.mark.describe('module resource handler')
    class TestModuleResourceHandler:

        @pytest.mark.it('returns the requested resource')
        def test_returns_the_requested_resource(self, server):
            res = server.get('/resources/node-red-node-cbor/a/path/text.txt')
            assert res.status == 200
            assert res.text == 'Some text data'

        @pytest.mark.it('404s invalid paths')
        def test_404s_invalid_paths(self, server):
            assert server.get('/resources/node-red-node-cbor/../a/path/text.txt').status == 404
            assert server.get('/resources/node-red-node-cbor/a/%2E%2E/%2E%2E/resources/a/path/text.txt').status == 404
            # A module that the registry does not have.
            assert server.get('/resources/test-module/a/path/text.txt').status == 404

    @pytest.mark.describe('editor ui handler')
    class TestEditorUiHandler:

        @pytest.mark.it('serves the editor')
        def test_serves_the_editor(self, server):
            res = server.get('/?editor')
            assert res.status == 200
            assert '<title>PNeX Flow</title>' in res.text

    @pytest.mark.describe('editor ui resource handler')
    class TestEditorUiResourceHandler:

        @pytest.mark.it('serves the editor resources')
        def test_serves_the_editor_resources(self, server):
            res = server.get('/favicon.ico')
            assert res.status == 200
            assert res.body == (STATIC / 'favicon.ico').read_bytes()
