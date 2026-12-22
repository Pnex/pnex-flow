"""Ported specs for the `examples` library (`library/examples.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/library/examples_spec.js` (v5.0.12).
The upstream spec stubs the example flows of the registry and `fs.readFile`. Here the server
reads the `examples` directory of each module in its static directory: `test-module` and the
scoped `@scope/test-module`. The `throw` example of the scoped module is a link to a missing file,
so reading it fails.
"""

import pytest

pytestmark = pytest.mark.timeout(60)


@pytest.mark.describe('runtime/library/examples')
class TestExamplesLibrary:

    @pytest.mark.describe('getEntry')
    class TestGetEntry:

        @pytest.mark.it('returns a flow example entry')
        def test_returns_a_flow_example_entry(self, server):
            res = server.get('/library/examples/flows/test-module/abc')
            assert res.status == 200
            assert res.text == 'Example flow result'

        @pytest.mark.it('returns a flow example listing - top level')
        def test_returns_a_flow_example_listing_top_level(self, server):
            res = server.get('/library/examples/flows')
            assert res.status == 200
            assert {'test-module', '@scope/test-module'} <= set(res.json())

        @pytest.mark.it('returns a flow example listing - in module')
        def test_returns_a_flow_example_listing_in_module(self, server):
            assert server.get('/library/examples/flows/test-module').json() == [{"fn": "abc"}]

        @pytest.mark.it('returns a flow example listing - in scoped module')
        def test_returns_a_flow_example_listing_in_scoped_module(self, server):
            assert server.get('/library/examples/flows/@scope/test-module').json() == [{"fn": "abc"}, {"fn": "throw"}]

        @pytest.mark.it('returns a flow example entry from scoped module')
        def test_returns_a_flow_example_entry_from_scoped_module(self, server):
            res = server.get('/library/examples/flows/@scope/test-module/abc')
            assert res.status == 200
            assert res.text == 'Example scope flow result'

        @pytest.mark.it('returns an error for unknown flow example entry')
        def test_returns_an_error_for_unknown_flow_example_entry(self, server):
            res = server.get('/library/examples/flows/unknown/abc')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

        @pytest.mark.it('returns an error for file load error - async')
        def test_returns_an_error_for_file_load_error_async(self, server):
            res = server.get('/library/examples/flows/test-module/unknown')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

        @pytest.mark.it('returns an error for file load error - sync')
        def test_returns_an_error_for_file_load_error_sync(self, server):
            res = server.get('/library/examples/flows/@scope/test-module/throw')
            assert res.status == 400
