"""Ported specs for the library part of the runtime API (`api/library.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/library_spec.js` (v5.0.12).
The upstream spec gives `getEntry` and `saveEntry` a stubbed library that fails with each error
code. Here the errors are real: a path out of the `local` library is `forbidden` (403), an
unknown example is `not_found` (404), any other error is 400.
"""

import json

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    files = {'lib/functions/abc': '// name: known\nreturn msg;', 'secret.txt': 'secret'}
    static = {'nodes/test-module/examples/abc.json': json.dumps([{"id": "x"}])}
    with RedServer(tmp_path_factory.mktemp('library'), files=files, static_files=static) as srv:
        yield srv


@pytest.mark.describe('runtime-api/library')
class TestRuntimeApiLibrary:

    @pytest.mark.describe('getEntry')
    class TestGetEntry:

        @pytest.mark.it('returns a known entry')
        def test_returns_a_known_entry(self, server):
            res = server.get('/library/local/functions/abc')
            assert res.status == 200
            assert res.text == 'return msg;'

        @pytest.mark.it('rejects a forbidden entry')
        def test_rejects_a_forbidden_entry(self, server):
            res = server.get('/library/local/functions/..%2F..%2Fsecret.txt')
            assert res.status == 403
            assert res.json()['code'] == 'forbidden'

        @pytest.mark.it('rejects an unknown entry')
        def test_rejects_an_unknown_entry(self, server):
            res = server.get('/library/examples/flows/unknown-module/abc')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

        @pytest.mark.it('rejects a blank (unknown) entry')
        def test_rejects_a_blank_unknown_entry(self, server):
            res = server.get('/library/examples/flows/test-module/unknown')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

        @pytest.mark.it('rejects unexpected error')
        def test_rejects_unexpected_error(self, server):
            res = server.get('/library/local/flows/missing')
            assert res.status == 400

    @pytest.mark.describe('saveEntry')
    class TestSaveEntry:

        @pytest.mark.it('saves an entry')
        def test_saves_an_entry(self, server):
            res = server.post('/library/local/functions/saved', {"a": 1, "text": "123"})
            assert res.status == 204
            assert (server.user_dir / 'lib/functions/saved').read_text() == '// a: 1\n123'

        @pytest.mark.it('rejects a forbidden entry')
        def test_rejects_a_forbidden_entry(self, server):
            res = server.post('/library/local/functions/..%2F..%2Fescaped', {"a": 1, "text": "123"})
            assert res.status == 403
            assert res.json()['code'] == 'forbidden'
            assert not (server.user_dir / 'escaped').exists()

        @pytest.mark.it('rejects an unknown entry')
        def test_rejects_an_unknown_entry(self, server):
            res = server.post('/library/local/unknown-type/abc', {"a": 1, "text": "123"})
            assert res.status == 400
