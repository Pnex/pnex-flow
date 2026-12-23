"""Ported specs for the editor router (`editor/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/index_spec.js` (v5.0.12).
Here the real server serves the editor. The page title is the product name, `PNeX Flow` (D3).
"""

import pytest
from websockets.sync.client import connect

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)


@pytest.mark.describe('api/editor/index')
class TestEditorIndex:

    @pytest.mark.describe('disabled the editor')
    class TestDisabled:

        @pytest.mark.it('disables the editor')
        def test_disables_the_editor(self, tmp_path):
            with RedServer(tmp_path, settings={"disableEditor": True}) as server:
                assert server.get('/').status == 404
                assert server.get('/theme').status == 404
                with pytest.raises(Exception):
                    connect(server.ws_url(), open_timeout=3).close()
                # The admin API stays.
                assert server.get('/flows').status == 200

    @pytest.mark.describe('enables the editor')
    class TestEnabled:

        @pytest.fixture(scope='class')
        def server(self, tmp_path_factory):
            with RedServer(tmp_path_factory.mktemp('editor')) as srv:
                yield srv

        @pytest.mark.it('serves the editor')
        def test_serves_the_editor(self, server):
            # `/` opens the App when the build has it (D35).
            res = server.get('/?editor')
            assert res.status == 200
            assert '<title>PNeX Flow</title>' in res.text
            assert 'red/red.min.js' in res.text

        @pytest.mark.it('serves icons')
        def test_serves_icons(self, server):
            res = server.get('/red/images/icons/arrow-in.svg')
            assert res.status == 200
            assert res.headers['content-type'].startswith('image/svg+xml')

        @pytest.mark.it('handles page not there')
        def test_handles_page_not_there(self, server):
            assert server.get('/foo').status == 404

        @pytest.mark.it('warns if runtime not started')
        def test_warns_if_runtime_not_started(self):
            # The binary starts the runtime before it listens. A web server that an embedder builds
            # without an engine (`WebServer` without `with_engine`) is the case upstream checks.
            from tests import pnex_flow
            from tests.editor_api import REPO_ROOT
            recorder = pnex_flow.log_add_recorder()
            try:
                status, body = pnex_flow.editor_get_without_runtime(str(REPO_ROOT / 'target' / 'ui_static'), '/')
                errors = [m["msg"] for m in pnex_flow.log_recorded(recorder) if m["level"] == 20]
            finally:
                pnex_flow.log_remove_recorder(recorder)
            assert status == 503
            assert body == "Not started"
            assert errors == ["PNeX Flow runtime not started"]
