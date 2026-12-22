"""Ported specs for the HTTP API helpers (`editor-api/lib/util.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/util_spec.js` (v5.0.12).
The upstream spec calls the helpers on stubbed requests. Here the real server shows their effect:
the error handler answers a request larger than `apiMaxLength`, and the language of the request
picks the help of the nodes in `GET /nodes`.
"""

import pytest

from tests.editor_api import RedServer, wait_for

pytestmark = pytest.mark.timeout(60)

JS_STACK = ("The log of other errors holds the stack trace of a JavaScript `Error`: the errors of "
            "PNeX Flow are Rust values without a JavaScript stack")


@pytest.mark.describe('api/util')
class TestApiUtil:

    @pytest.mark.describe('errorHandler')
    class TestErrorHandler:

        @pytest.mark.it('logs an error for request entity too large')
        def test_logs_an_error_for_request_entity_too_large(self, tmp_path):
            with RedServer(tmp_path, settings={"apiMaxLength": "1kb"}) as server:
                res = server.post('/flows', [{"id": "x" * 2048, "type": "tab"}])
                assert res.status == 400
                assert res.json() == {"error": "unexpected_error", "message": "Error: request entity too large"}
                assert wait_for(lambda: 'request entity too large' in server.log())
                # A request under the limit is accepted.
                assert server.post('/flows', []).status == 204

        @pytest.mark.skip(reason=JS_STACK)
        @pytest.mark.it('logs an error plus stack for other errors')
        def test_logs_an_error_plus_stack_for_other_errors(self):
            pass

    @pytest.mark.describe('determineLangFromHeaders')
    class TestDetermineLangFromHeaders:

        @pytest.fixture(scope='class')
        def server(self, tmp_path_factory):
            with RedServer(tmp_path_factory.mktemp('lang')) as srv:
                yield srv

        @staticmethod
        def _inject_help(server, headers):
            html = server.get('/nodes/node-red/inject', headers).text
            start = html.index('data-help-name="inject"')
            return html[start:start + 400]

        @pytest.mark.it('returns the default lang if non provided')
        def test_returns_the_default_lang_if_non_provided(self, server):
            help_text = self._inject_help(server, {'Accept': 'text/html'})
            assert 'Injects a message into a flow' in help_text

        @pytest.mark.it('returns the first language accepted')
        def test_returns_the_first_language_accepted(self, server):
            help_text = self._inject_help(server, {'Accept': 'text/html', 'Accept-Language': 'fr-FR,en-GB'})
            assert 'Injects a message into a flow' not in help_text
            assert self._inject_help(server, {'Accept': 'text/html', 'Accept-Language': 'fr'}) == help_text
