"""The App (`ui/`) under `httpAdminRoot`. No upstream spec: the App is not in Node-RED."""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

PAGE = '<html><head></head><script src="/app/assets/app.js"></script></html>'
STATIC = {'app/index.html': PAGE, 'app/assets/app.js': 'load("/app/assets/app.wasm")', 'app/assets/a.svg': '"/app/"'}


def test_app_under_an_admin_root(tmp_path):
    with RedServer(tmp_path, settings={"httpAdminRoot": "/red"}, static_files=STATIC) as server:
        for path in ('/red/app/', '/red/app/nodes', '/red/app/editor?flow=1'):
            page = server.get(path)
            assert page.status == 200
            assert '<meta name="pnex-admin-root" content="/red">' in page.text
            assert 'src="/red/app/assets/app.js"' in page.text
        assert server.get('/red/app/assets/app.js').text == 'load("/red/app/assets/app.wasm")'
        # Only the page and the scripts change.
        assert server.get('/red/app/assets/a.svg').text == '"/app/"'
        assert server.get('/red/app/assets/..%2f..%2f..%2fpnex-flow.toml').status in (400, 404)
        assert server.get('/red/app/assets/no.js').status == 404
        assert server.get('/red/app').headers['location'] == '/red/app/'


def test_app_at_the_root_is_the_file(tmp_path):
    with RedServer(tmp_path, static_files=STATIC) as server:
        assert server.get('/app/').text == PAGE
        assert server.get('/app/editor').text == PAGE


@pytest.mark.parametrize('root', ['', '/red'])
def test_the_app_is_the_default_editor(tmp_path, root):
    with RedServer(tmp_path, settings={"httpAdminRoot": root or "/"}, static_files=STATIC) as server:
        res = server.get(f'{root}/')
        assert (res.status, res.headers['location']) == (302, 'app/')
        for query in ('editor', 'access_token=1'):
            page = server.get(f'{root}/?{query}')
            assert page.status == 200
            assert 'red/red.min.js' in page.text
