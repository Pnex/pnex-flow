"""Ported specs for the embedded languages of the Monaco code editor
(`editor-client/src/js/ui/editors/code-editors/monaco-embedded.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-client/ui/editors/code-editors/monaco-embedded_spec.js` (v5.0.12). See `tests/editor_client/__init__.py`.
"""

import pytest

from tests.editor_client import run_upstream_it

SPEC = 'test/unit/@node-red/editor-client/ui/editors/code-editors/monaco-embedded_spec.js'
MODULE = 'ui/editors/code-editors/monaco-embedded.js'

pytestmark = pytest.mark.timeout(60)


@pytest.mark.describe('editor-client/ui/editors/code-editors/monaco-embedded')
class TestModule:

    @pytest.mark.describe('findScriptRegions')
    class TestFindScriptRegions:

        @pytest.mark.it('finds inline JavaScript and skips src and non-JavaScript types')
        def test_0001(self, request):
            run_upstream_it(request, SPEC, MODULE)

    @pytest.mark.describe('findStyleRegions')
    class TestFindStyleRegions:

        @pytest.mark.it('finds style blocks and their language')
        def test_0002(self, request):
            run_upstream_it(request, SPEC, MODULE)

    @pytest.mark.describe('createEmbeddedDocument')
    class TestCreateEmbeddedDocument:

        @pytest.mark.it('blanks everything outside the regions and keeps lines and columns')
        def test_0003(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('replaces mustache placeholders with a same-length null')
        def test_0004(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('leaves mustache outside the regions blank')
        def test_0005(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('inserts text and maps offsets both ways')
        def test_0006(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('knows which offsets are inside a region')
        def test_0007(self, request):
            run_upstream_it(request, SPEC, MODULE)

    @pytest.mark.describe('usesHtmlWorker')
    class TestUsesHtmlWorker:

        @pytest.mark.it("is false for languages that weren't registered with registerHTMLLanguage")
        def test_0008(self, request):
            run_upstream_it(request, SPEC, MODULE)
