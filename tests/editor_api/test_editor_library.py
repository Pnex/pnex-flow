"""Ported specs for the library routes of the editor (`editor/library.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/library_spec.js` (v5.0.10).
The upstream spec stubs `runtime.library`. Here the `local` library of the server stores its
entries in `<userDir>/lib/<type>/`, as the upstream `localfilesystem` storage does. The spec's
`non-flow` type is not a type of the runtime, so these tests use `functions`, the type of the
function node library.
"""

import json

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)


@pytest.fixture
def server(tmp_path):
    files = {
        'lib/flows/abc.json': json.dumps({"a": 1, "b": 2}),
        'lib/flows/dir/def/one.json': '[]',
        'lib/flows/dir/def/sub/two.json': '[]',
        'lib/functions/xyz': '// name: my function\n// outputs: 1\nreturn msg;',
        'lib/functions/abc2/def/fn.js': '// name: f\n// a: 1\nreturn null;',
    }
    with RedServer(tmp_path, files=files) as srv:
        yield srv


@pytest.mark.describe('api/editor/library')
class TestEditorLibrary:

    @pytest.mark.it('returns an individual entry - flow type')
    def test_returns_an_individual_entry_flow_type(self, server):
        res = server.get('/library/local/flows/abc')
        assert res.status == 200
        assert res.headers['content-type'].startswith('application/json')
        assert res.json() == {"a": 1, "b": 2}

    @pytest.mark.it('returns a directory listing - flow type')
    def test_returns_a_directory_listing_flow_type(self, server):
        res = server.get('/library/local/flows/dir/def')
        assert res.status == 200
        assert res.json() == ["sub", {"fn": "one.json"}]

    @pytest.mark.it('returns an individual entry - non-flow type')
    def test_returns_an_individual_entry_non_flow_type(self, server):
        res = server.get('/library/local/functions/xyz')
        assert res.status == 200
        assert res.headers['content-type'].startswith('text/plain')
        assert res.text == 'return msg;'

    @pytest.mark.it('returns a directory listing - non-flow type')
    def test_returns_a_directory_listing_non_flow_type(self, server):
        res = server.get('/library/local/functions/abc2/def')
        assert res.status == 200
        assert res.json() == [{"name": "f", "a": "1", "fn": "fn.js"}]

    @pytest.mark.it('returns an error on individual get')
    def test_returns_an_error_on_individual_get(self, server):
        res = server.get('/library/local/flows/123')
        assert res.status == 400
        body = res.json()
        assert body['code'] == 'ENOENT'
        assert body['message'].startswith('ENOENT: no such file or directory')

    @pytest.mark.it('saves an individual entry - flow type')
    def test_saves_an_individual_entry_flow_type(self, server):
        res = server.post('/library/local/flows/abc/def', {"a": 1, "b": 2, "c": 3})
        assert res.status == 204
        saved = (server.user_dir / 'lib/flows/abc/def.json').read_text()
        assert saved == json.dumps({"a": 1, "b": 2, "c": 3}, separators=(',', ':'))
        assert server.get('/library/local/flows/abc/def').json() == {"a": 1, "b": 2, "c": 3}

    @pytest.mark.it('saves an individual entry - non-flow type')
    def test_saves_an_individual_entry_non_flow_type(self, server):
        res = server.post('/library/local/functions/abc/def', {"a": "1", "b": "2", "text": "123"})
        assert res.status == 204
        assert (server.user_dir / 'lib/functions/abc/def').read_text() == '// a: 1\n// b: 2\n123'
        assert server.get('/library/local/functions/abc/def').text == '123'

    @pytest.mark.it('returns an error on individual save')
    def test_returns_an_error_on_individual_save(self, server):
        res = server.post('/library/local/non-flow/abc/def', {"a": 1, "b": 2, "text": "123"})
        assert res.status == 400
        assert res.json() == {"code": "unexpected_error", "message": "Error"}
        # The examples library is read-only.
        res = server.post('/library/examples/flows/abc', {"a": 1})
        assert res.status == 400
        assert res.json() == {"code": "unexpected_error", "message": "Error"}
