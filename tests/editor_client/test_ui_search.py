"""Ported specs for the editor search (`editor-client/src/js/ui/search.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-client/ui/search_spec.js` (v5.0.10). See `tests/editor_client/__init__.py`.
"""

import pytest

from tests.editor_client import run_upstream_it

SPEC = 'test/unit/@node-red/editor-client/ui/search_spec.js'
MODULE = 'ui/search.js'

pytestmark = pytest.mark.timeout(60)


@pytest.mark.describe('editor-client/ui/search')
class TestModule:

    @pytest.mark.describe('indexNode')
    class TestIndexNode:

        @pytest.mark.it('finds __proto__ in node labels without changing Object.prototype')
        def test_0001(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('finds __proto__ in node properties without changing Object.prototype')
        def test_0002(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('preserves original label casing in search results')
        def test_0003(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('indexes node with mixed case label correctly')
        def test_0004(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('handles uppercase labels')
        def test_0005(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('handles lowercase labels')
        def test_0006(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('stores node reference correctly')
        def test_0007(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('handles nodes without labels by falling back to id')
        def test_0008(self, request):
            run_upstream_it(request, SPEC, MODULE)

    @pytest.mark.describe('search')
    class TestSearch:

        @pytest.mark.it('finds nodes with case-insensitive search')
        def test_0009(self, request):
            run_upstream_it(request, SPEC, MODULE)

        @pytest.mark.it('returns preserved casing in search results')
        def test_0010(self, request):
            run_upstream_it(request, SPEC, MODULE)
