"""Spec of the npm installer (`@node-red/registry/lib/installer.js`), skipped.

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/installer_spec.js` (v5.0.12).
Each test runs npm to install, update or remove a module: PNeX Flow has no npm.
"""

import pytest

from tests.registry import NPM


@pytest.mark.describe('nodes/registry/installer')
class TestInstaller:

    @pytest.mark.describe('installs module')
    class TestInstallsModule:

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects module name that includes version')
        def test_0001(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects missing module name')
        def test_0002(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects null module name')
        def test_0003(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects invalid url')
        def test_0004(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects when npm returns a 404')
        def test_0005(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects when npm does not find specified version')
        def test_0006(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects when update requested to existing version')
        def test_0007(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects when update requested to existing version and url')
        def test_0008(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects with generic error')
        def test_0009(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('succeeds when module is found')
        def test_0010(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects when non-existant path is provided')
        def test_0011(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('succeeds when path is valid node-red module')
        def test_0012(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('succeeds when url is valid node-red module')
        def test_0013(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('succeeds when file path is valid node-red module')
        def test_0014(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('triggers preInstall and postInstall hooks')
        def test_0015(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('fails install if preInstall hook fails')
        def test_0016(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('skips invoking npm if preInstall returns false')
        def test_0017(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rollsback install if postInstall hook fails')
        def test_0018(self):
            pass

        @pytest.mark.describe('allowUpdate lists')
        class TestAllowupdateLists:

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('rejects when update requested with allowUpdate set to false')
            def test_0019(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('succeeds when update requested with module not on denyUpdateList')
            def test_0020(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('rejects when update requested with module on denyUpdateList')
            def test_0021(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('succeeds when update requested with module on allowUpdateList')
            def test_0022(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('rejects when update requested with module not on allowUpdateList')
            def test_0023(self):
                pass

    @pytest.mark.describe('installs module from tarball')
    class TestInstallsModuleFromTarball:

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('succeeds when tarball contains valid node-red module')
        def test_tarball_0001(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects tarball with path traversal in version')
        def test_tarball_0002(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects tarball that would be written outside the nodes directory')
        def test_tarball_0003(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects tarball with invalid version')
        def test_tarball_0004(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects tarball with missing version')
        def test_tarball_0005(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('removes the tarball if the install fails')
        def test_tarball_1(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('restores the previous tarball if the install fails')
        def test_tarball_2(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects tarball that would replace the tarball of a different module')
        def test_tarball_3(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects a version that is not a semver range or dist-tag')
        def test_version_1(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('accepts a dist-tag version')
        def test_version_2(self):
            pass

        @pytest.mark.describe('with allowList/denyList')
        class TestWithAllowList:

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('rejects url that contains a different module to the one named')
            def test_allow_list_1(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('rejects url that contains a module not on the allowList')
            def test_allow_list_2(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('rejects uploaded tarball of a module not on the allowList before writing it')
            def test_allow_list_3(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('does not replace an existing tarball when the upload is not allowed')
            def test_allow_list_4(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('rejects git url')
            def test_allow_list_5(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('rejects local tgz that contains a different module to the one named')
            def test_allow_list_6(self):
                pass

            @pytest.mark.skip(reason=NPM)
            @pytest.mark.it('installs the downloaded tarball of an allowed module from a url')
            def test_allow_list_7(self):
                pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects tarball with path traversal in name')
        def test_tarball_0006(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects tarball with missing name')
        def test_tarball_0007(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects tarball when upload is disabled')
        def test_tarball_0008(self):
            pass

    @pytest.mark.describe('uninstalls module')
    class TestUninstallsModule:

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects invalid module names')
        def test_0024(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('rejects with generic error')
        def test_0025(self):
            pass

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('succeeds when module is found')
        def test_0026(self):
            pass
