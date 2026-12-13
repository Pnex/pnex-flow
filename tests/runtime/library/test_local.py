"""Ported specs for the `local` library (`library/local.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/library/local_spec.js` (v5.0.10).
The upstream spec stubs the storage. Here the `local` library of the real server keeps its
entries in `<userDir>/lib/<type>/`, as the upstream `localfilesystem` storage.
"""

import json

import pytest

pytestmark = pytest.mark.timeout(60)


@pytest.mark.describe('runtime/library/local')
class TestLocalLibrary:

    @pytest.mark.describe('getEntry')
    class TestGetEntry:

        @pytest.mark.it('returns a registered non-flow entry')
        def test_returns_a_registered_non_flow_entry(self, server):
            res = server.get('/library/local/functions/abc')
            assert res.status == 200
            assert res.text == 'return msg;'
            # The meta lines of the entry are in the listing.
            assert server.get('/library/local/functions').json() == [{"name": "local function", "fn": "abc"}]

        @pytest.mark.it('returns a flow entry')
        def test_returns_a_flow_entry(self, server):
            res = server.get('/library/local/flows/abc')
            assert res.status == 200
            assert res.json() == [{"id": "local-flow"}]

    @pytest.mark.describe('saveEntry')
    class TestSaveEntry:

        @pytest.mark.it('saves a flow entry')
        def test_saves_a_flow_entry(self, server):
            assert server.post('/library/local/flows/dir/local', {"id": "body"}).status == 204
            assert json.loads((server.user_dir / 'lib/flows/dir/local.json').read_text()) == {"id": "body"}
            assert server.get('/library/local/flows/dir/local').json() == {"id": "body"}

        @pytest.mark.it('saves a non-flow entry')
        def test_saves_a_non_flow_entry(self, server):
            res = server.post('/library/local/functions/dir/local', {"id": "meta", "text": "body"})
            assert res.status == 204
            assert (server.user_dir / 'lib/functions/dir/local').read_text() == '// id: meta\nbody'
            assert server.get('/library/local/functions/dir/local').text == 'body'
            assert server.get('/library/local/functions/dir').json() == [{"id": "meta", "fn": "local"}]
