"""Spec of the external modules of the function node (`@node-red/registry/lib/externalModules.js`),
skipped.

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/externalModules_spec.js` (v5.0.12).
Each test installs an npm module for the `libs` of a function node, or loads one with `require` or
`import`. The refusal of PNeX Flow is checked by the function node specs
(`tests/nodes/function/test_function_node.py`).
"""

import pytest

from tests.registry import EXTERNAL


@pytest.mark.describe('externalModules api')
class TestExternalModules:

    @pytest.mark.describe('checkFlowDependencies')
    class TestCheckflowdependencies:

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('does nothing when no types are registered')
        def test_0001(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('skips install for modules already installed')
        def test_0002(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('skips install for built-in modules')
        def test_0003(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('skips install for node: prefixed built-in modules')
        def test_0004(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('installs missing modules')
        def test_0005(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('calls pre/postInstall hooks')
        def test_0006(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('skips npm install if preInstall returns false')
        def test_0007(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('installs missing modules from inside subflow module')
        def test_0008(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - 404')
        def test_0009(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - target')
        def test_0010(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - unexpected')
        def test_0011(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - multiple')
        def test_0012(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - install disabled')
        def test_0013(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - module disallowed')
        def test_0014(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - node: prefixed built-in module disallowed')
        def test_check_1(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - invalid version spec')
        def test_check_2(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('installs modules with a valid version spec')
        def test_check_3(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - path traversal in module name')
        def test_check_4(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('reports install fail - built-in module disallowed')
        def test_0015(self):
            pass

    @pytest.mark.describe('require')
    class TestRequire:

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('requires built-in modules')
        def test_0016(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('requires node: prefixed built-in modules')
        def test_0017(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects unknown modules')
        def test_0018(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects disallowed modules')
        def test_0019(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('requires a subpath of an allowed external module')
        def test_require_1(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects disallowed built-in modules using node: prefix, version or subpath')
        def test_require_2(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects disallowed modules using a subpath')
        def test_require_3(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects module paths that escape the module directory')
        def test_require_4(self):
            pass

    @pytest.mark.describe('import')
    class TestImport:

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('import built-in modules')
        def test_0020(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('imports external modules using export aliasing')
        def test_0021(self):
            pass

        @pytest.mark.describe("ESM packages with only an 'import' export condition")
        class TestEsmPackagesWithOnlyAnImportExportCondition:

            @pytest.mark.skip(reason=EXTERNAL)
            @pytest.mark.it('imports the main export')
            def test_0022(self):
                pass

            @pytest.mark.skip(reason=EXTERNAL)
            @pytest.mark.it('imports a scoped package main export')
            def test_0023(self):
                pass

            @pytest.mark.skip(reason=EXTERNAL)
            @pytest.mark.it('imports a subpath export using nested conditions')
            def test_0024(self):
                pass

            @pytest.mark.skip(reason=EXTERNAL)
            @pytest.mark.it('imports a subpath pattern export')
            def test_0025(self):
                pass

            @pytest.mark.skip(reason=EXTERNAL)
            @pytest.mark.it('rejects an unexported subpath')
            def test_0026(self):
                pass

            @pytest.mark.skip(reason=EXTERNAL)
            @pytest.mark.it('rejects export targets outside of the package')
            def test_0027(self):
                pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects unknown modules')
        def test_0028(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects disallowed modules')
        def test_0029(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects disallowed built-in modules using node: prefix, version or subpath')
        def test_import_1(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects disallowed modules using a subpath')
        def test_import_2(self):
            pass

        @pytest.mark.skip(reason=EXTERNAL)
        @pytest.mark.it('rejects module paths that escape the module directory')
        def test_import_3(self):
            pass
