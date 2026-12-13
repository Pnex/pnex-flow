"""Ported specs for the runtime library (`library/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/library/index_spec.js` (v5.0.10).
The upstream spec stubs the `local` and `examples` libraries. Here the real server answers the
library routes of the editor: the `local` library under `<userDir>/lib`, the `examples` library
from the `examples` directories of the modules. The library types are `flows` and the types the
core nodes register (`functions`, `templates`).
"""

import json

import pytest

pytestmark = pytest.mark.timeout(60)


def _error(res):
    assert res.status == 400
    return res.json()


@pytest.mark.describe('runtime/library')
class TestRuntimeLibrary:

    @pytest.mark.describe('getLibraries')
    class TestGetLibraries:

        @pytest.mark.it('returns the default and examples libraries')
        def test_returns_the_default_and_examples_libraries(self, server):
            libs = server.get('/settings').json()['libraries']
            assert len(libs) == 2
            assert libs[0] == {"id": "local", "label": "editor:library.types.local", "user": False,
                               "icon": "font-awesome/fa-hdd-o"}
            assert libs[1] == {"id": "examples", "label": "editor:library.types.examples", "user": False,
                               "icon": "font-awesome/fa-life-ring", "types": ["flows"], "readOnly": True}

        @pytest.mark.skip(reason="A library of `editorTheme.library.sources` comes from a plugin of type "
                                 "`node-red-library-source`: a Node.js module that gives a JavaScript class. "
                                 "PNeX Flow has no Node.js plugins")
        @pytest.mark.it('returns the libraries from settings')
        def test_returns_the_libraries_from_settings(self, server):
            pass

    @pytest.mark.describe('getEntry')
    class TestGetEntry:

        @pytest.mark.it('throws error for unregistered type')
        def test_throws_error_for_unregistered_type(self, server):
            assert _error(server.get('/library/local/unknown/abc'))['message'] == 'Unknown library type: unknown'

        @pytest.mark.it('throws error for unknown library')
        def test_throws_error_for_unknown_library(self, server):
            assert _error(server.get('/library/unknown/flows/abc'))['message'] == 'Unknown library: unknown'

        @pytest.mark.it('returns a registered non-flow entry')
        def test_returns_a_registered_non_flow_entry(self, server):
            res = server.get('/library/local/functions/abc')
            assert res.status == 200
            assert res.text == 'return msg;'

        @pytest.mark.it('returns a flow entry')
        def test_returns_a_flow_entry(self, server):
            res = server.get('/library/local/flows/abc')
            assert res.status == 200
            assert res.json() == [{"id": "local-flow"}]

        @pytest.mark.it('returns a flow example entry')
        def test_returns_a_flow_example_entry(self, server):
            res = server.get('/library/examples/flows/test-module/abc')
            assert res.status == 200
            assert res.text == 'Example flow result'

    @pytest.mark.describe('saveEntry')
    class TestSaveEntry:

        @pytest.mark.it('throws error for unknown library')
        def test_throws_error_for_unknown_library(self, server):
            _error(server.post('/library/unknown/flows/abc', {"id": "body"}))

        @pytest.mark.it('throws error for unregistered type')
        def test_throws_error_for_unregistered_type(self, server):
            _error(server.post('/library/local/unknown/abc', {"id": "body"}))
            assert not (server.user_dir / 'lib/unknown').exists()

        @pytest.mark.it('throws error for save to readonly library')
        def test_throws_error_for_save_to_readonly_library(self, server):
            _error(server.post('/library/examples/flows/abc', {"id": "body"}))
            assert server.get('/library/examples/flows/abc').status == 404

        @pytest.mark.it('saves a flow entry')
        def test_saves_a_flow_entry(self, server):
            assert server.post('/library/local/flows/saved', {"id": "body"}).status == 204
            assert json.loads((server.user_dir / 'lib/flows/saved.json').read_text()) == {"id": "body"}

        @pytest.mark.it('saves a non-flow entry')
        def test_saves_a_non_flow_entry(self, server):
            assert server.post('/library/local/functions/saved', {"id": "meta", "text": "body"}).status == 204
            assert (server.user_dir / 'lib/functions/saved').read_text() == '// id: meta\nbody'
