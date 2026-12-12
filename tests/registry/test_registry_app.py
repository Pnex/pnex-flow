"""The node registry in a running `pnex-flow` (not an upstream spec).

The specs of `@node-red/registry` drive the registry directly. These tests check that the
application uses it: the subflow modules of `<userDir>/node_modules`, the palette allow and deny
lists, and the icons of `<userDir>/lib/icons`.
"""

import json
import urllib.request

import pytest

from tests.editor_api import RedServer, wait_for
from tests.registry import RESOURCES

pytestmark = pytest.mark.timeout(60)

GREETER = {
    "id": "sf1", "type": "subflow", "name": "Greeter", "info": "Says *hello*", "category": "",
    "in": [{"x": 50, "y": 30, "wires": [{"id": "c1"}]}],
    "out": [{"x": 300, "y": 30, "wires": [{"id": "c1", "port": 0}]}],
    "env": [{"name": "GREETING", "type": "str", "value": "default"}],
    "meta": {"module": "node-red-contrib-greeter", "type": "greeter", "version": "1.0.0"},
    "color": "#DDAA99",
    "flow": [{"id": "c1", "type": "change", "z": "sf1", "x": 150, "y": 30, "wires": [[]],
              "rules": [{"t": "set", "p": "payload", "pt": "msg", "to": "GREETING", "tot": "env"}]}],
}


def _package(name, nodes):
    return json.dumps({"name": name, "version": "1.0.0", "node-red": {"nodes": nodes}})


@pytest.mark.describe('PNeX Flow node registry')
class TestRegistryApp:

    @pytest.mark.it('runs the subflow modules of the user directory')
    def test_subflow_module(self, tmp_path):
        flows = [
            {"id": "t1", "type": "tab", "label": "Flow 1"},
            {"id": "h1", "z": "t1", "type": "http in", "url": "/greet", "method": "get", "wires": [["g1"]]},
            {"id": "g1", "z": "t1", "type": "greeter", "GREETING": "hello", "wires": [["r1"]]},
            {"id": "r1", "z": "t1", "type": "http response", "wires": []},
        ]
        files = {
            'node_modules/node-red-contrib-greeter/package.json': _package(
                "node-red-contrib-greeter", {"greeter": "greeter.json"}),
            'node_modules/node-red-contrib-greeter/greeter.json': json.dumps(GREETER),
            'node_modules/node-red-contrib-js/package.json': _package("node-red-contrib-js", {"js": "js.js"}),
        }
        with RedServer(tmp_path / 'user', flows=flows, files=files) as server:
            def greet():
                try:
                    with urllib.request.urlopen(f'http://127.0.0.1:{server.port}/greet', timeout=2) as res:
                        return res.read().decode()
                except OSError:
                    return None
            assert wait_for(greet, timeout=10) == "hello"
            nodes = server.get('/nodes', headers={'Accept': 'application/json'}).json()
            greeter = next(n for n in nodes if n["id"] == "node-red-contrib-greeter/greeter")
            assert greeter["types"] == ["greeter"]
            assert greeter["enabled"] is True
            assert not any(n["module"] == "node-red-contrib-js" for n in nodes)
            html = server.get('/nodes').text
            assert '<!-- --- [red-module:node-red-contrib-greeter/greeter] --- -->' in html
            assert 'RED.nodes.registerType("greeter",{' in html
            assert 'node-red-contrib-js' in server.log()
            # A type that the flows use cannot be disabled.
            res = server.put('/nodes/node-red-contrib-greeter/greeter', {"enabled": False})
            assert res.status == 400
            assert res.json()["code"] == "type_in_use", res.text

    @pytest.mark.it('applies the palette allow and deny lists to the node modules')
    def test_palette_lists(self, tmp_path):
        settings = {"externalModules": {"palette": {"denyList": ["node-red-node-cbor"]}}}
        with RedServer(tmp_path / 'user', settings=settings) as server:
            nodes = server.get('/nodes', headers={'Accept': 'application/json'}).json()
            modules = {n["module"] for n in nodes}
            assert "node-red-node-cbor" not in modules
            assert "node-red" in modules
            assert server.get('/nodes/node-red-node-cbor', headers={'Accept': 'application/json'}).status == 404

    @pytest.mark.it('serves the icons of the user directory')
    def test_user_icons(self, tmp_path):
        icon = (RESOURCES / 'userDir' / 'lib' / 'icons' / 'test_icon.png').read_bytes()
        user = tmp_path / 'user'
        (user / 'lib' / 'icons').mkdir(parents=True)
        (user / 'lib' / 'icons' / 'test_icon.png').write_bytes(icon)
        (user / 'lib' / 'icons' / 'file.txt').write_text('not an icon')
        with RedServer(user) as server:
            icons = server.get('/icons').json()
            assert "test_icon.png" in icons["node-red"]
            assert "file.txt" not in icons["node-red"]
            res = server.get('/icons/node-red/test_icon.png')
            assert res.status == 200
            assert res.body == icon
            # An icon of another module falls back to the `node-red` icons, as upstream.
            assert server.get('/icons/some-module/test_icon.png').body == icon
