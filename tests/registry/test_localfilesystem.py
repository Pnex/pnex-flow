"""Ported spec of the node files (`@node-red/registry/lib/localfilesystem.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/localfilesystem_spec.js` (v5.0.12).
Upstream scans directories and `node_modules` for the JavaScript files of the nodes. PNeX Flow
node types are Rust, linked at build time (D5): `registry_get_node_files` gives the linked modules
and the icons of `<userDir>/lib/icons` (`crates/core/src/runtime/registry/localfilesystem.rs`). The
tests that scan for JavaScript node files or npm packages are skipped.
"""

import pytest

from tests import *
from tests.registry import PLACEHOLDER, RESOURCES, SCAN


@pytest.mark.describe('red/nodes/registry/localfilesystem')
class TestLocalFileSystem:

    @pytest.mark.describe('#getNodeFiles')
    class TestGetnodefiles:

        @pytest.mark.it('Finds all the node files in the resources tree')
        def test_finds_all_the_node_files(self):
            # Upstream has an empty body. Here: the linked node sets, by module and name.
            files = pnex_flow.registry_get_node_files()
            core = files["node-red"]
            assert core["name"] == "node-red"
            for name in ("inject", "debug", "function"):
                assert core["nodes"][name]["module"] == "node-red"
                assert core["nodes"][name]["name"] == name
                assert core["nodes"][name]["id"] == f"node-red/{name}"
            assert "inject" in core["nodes"]["inject"]["types"]

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Includes node files from settings')
        def test_0001(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Excludes node files from settings')
        def test_0002(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds nodes in userDir/nodes')
        def test_0003(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds nodes in settings.nodesDir (string)')
        def test_0004(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds nodes in settings.nodesDir (string,relative path)')
        def test_0005(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds nodes in settings.nodesDir (array)')
        def test_0006(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds nodes and icons only in nodesDir with files, icons and valid node-red packages')
        def test_0007(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Should not find node-red node in nodesDir with files, icons and valid node-red packages')
        def test_0008(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Should not find node-red node in nodesDir when regular package and valid node-red packages')
        def test_0009(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds nodes module path')
        def test_0010(self):
            pass

        @pytest.mark.skip(reason=PLACEHOLDER)
        @pytest.mark.it('finds locales directory')
        def test_0011(self):
            pass

        @pytest.mark.skip(reason=PLACEHOLDER)
        @pytest.mark.it('finds icon path directory')
        def test_0012(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('scans icon files in the resources tree')
        def test_0013(self):
            pass

        @pytest.mark.it('scans icons dir in library')
        def test_scans_icons_dir_in_library(self):
            files = pnex_flow.registry_get_node_files(str(RESOURCES / 'userDir'))
            assert "icons" in files["node-red"]
            assert len(files["node-red"]["icons"]) == 1
            assert files["node-red"]["icons"][0]["path"] == str(RESOURCES / 'userDir' / 'lib' / 'icons')
            # `file.txt` is not an icon.
            assert files["node-red"]["icons"][0]["icons"] == ["test_icon.png"]

    @pytest.mark.describe('#getModuleFiles')
    class TestGetmodulefiles:

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('gets a nodes module files')
        def test_0014(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds only 1 node-red node in nodesDir amongst legacy nodes and regular nodes')
        def test_0015(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds a node-red node in nodesDir with a sub dir containing valid node-red package')
        def test_0016(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds 2 node-red modules and 1 plugin in nodesDir (in root of dir)')
        def test_0017(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('Finds 2 node-red modules and 1 plugin in nodesDir pointing to a node_modules dir')
        def test_0018(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it("throws an error if a node isn't found")
        def test_0019(self):
            pass

        @pytest.mark.skip(reason=PLACEHOLDER)
        @pytest.mark.it('finds locales directory')
        def test_0020(self):
            pass

        @pytest.mark.skip(reason=PLACEHOLDER)
        @pytest.mark.it('finds icon path directory')
        def test_0021(self):
            pass

        @pytest.mark.skip(reason=SCAN)
        @pytest.mark.it('scans icon files with a module file')
        def test_0022(self):
            pass
