"""Ported specs for the runtime start and stop (`runtime/lib/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/index_spec.js` (v5.0.12).
The upstream spec stubs the parts of the runtime and checks the calls. Here the real `pnex-flow`
binary starts and stops, and the tests check the effect: the routes answer, the log has the
messages of the start, the node list loses its missing modules, the context is flushed at stop.
"""

import json
import re
import time

import pytest

from tests.editor_api import RedServer, wait_for

pytestmark = pytest.mark.timeout(60)

NPM = ("Installing the missing modules (`autoInstallModules`, `externalModules.autoInstall`) needs npm "
       "and the Node.js module loader: PNeX Flow links its nodes into the binary")

MISSING = {
    "module": {"name": "module", "version": "1.0.0", "local": False, "user": True, "nodes": {
        "set": {"name": "set", "types": ["typeA", "typeB"], "enabled": True, "local": False, "user": True,
                "module": "module"}}},
}


@pytest.mark.describe('runtime')
class TestRuntime:

    @pytest.mark.it('stops components')
    def test_stops_components(self, tmp_path):
        config = {"runtime": {"context": {"default": "file", "stores": {
            "file": {"provider": "localfilesystem", "dir": str(tmp_path / "store"), "flushInterval": 3600},
        }}}}
        flows = [{"id": "f1", "type": "tab", "label": "Flow 1"},
                 {"id": "1234", "type": "function", "z": "f1", "func": "return msg;", "outputs": 1,
                  "initialize": "global.set('stopped', 'flushed');", "x": 10, "y": 10, "wires": [[]]}]
        server = RedServer(tmp_path, flows=flows, config=config).start()
        assert wait_for(lambda: server.get('/context/global').json().get('file', {}).get('stopped'))
        global_file = tmp_path / 'store' / 'context' / 'global' / 'global.json'
        # The store keeps the value in its cache until it closes.
        assert not global_file.exists()
        server.stop()
        assert server.process.returncode == 0
        # The flows stopped and the context store closed: its cache is on the disk.
        assert json.loads(global_file.read_text()) == {"stopped": "flushed"}
        assert '[info] Stopped flows' in server.log()

    @pytest.mark.describe('init')
    class TestInit:

        @pytest.mark.it('initialises components')
        def test_initialises_components(self, tmp_path):
            with RedServer(tmp_path) as server:
                assert server.get('/settings').status == 200
                assert any(s['id'] == 'node-red/inject' for s in server.get('/nodes', {'Accept': 'application/json'}).json())

        @pytest.mark.it('returns version')
        def test_returns_version(self, tmp_path):
            with RedServer(tmp_path) as server:
                assert re.match(r'^\d+\.\d+\.\d+(-.*)?$', server.get('/settings').json()['version'])

    @pytest.mark.describe('start')
    class TestStart:

        @pytest.mark.it('reports errored/missing modules')
        def test_reports_errored_missing_modules(self, tmp_path):
            files = {'.config.nodes.json': json.dumps(MISSING)}
            with RedServer(tmp_path, files=files) as server:
                log = server.log()
                assert 'Missing node modules:' in log
                assert ' - module (1.0.0): typeA, typeB' in log
                assert 'Removing modules from config' in log
                # `cleanModuleList`: the node list no longer has the module.
                nodes = json.loads((tmp_path / '.config.nodes.json').read_text())
                assert 'module' not in nodes
                assert 'node-red' in nodes

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('initiates load of missing modules')
        def test_initiates_load_of_missing_modules(self, tmp_path):
            pass

        @pytest.mark.skip(reason="An errored node set is a Node.js module that fails to load (`require`): "
                                 "PNeX Flow links its nodes into the binary, so no node set can fail to load")
        @pytest.mark.it('reports errored modules when verbose is enabled')
        def test_reports_errored_modules_when_verbose_is_enabled(self, tmp_path):
            pass

        @pytest.mark.it('reports runtime metrics')
        def test_reports_runtime_metrics(self, tmp_path):
            config = {"runtimeMetricInterval": 200, "logging": {"console": {"level": "info", "metrics": True}}}
            with RedServer(tmp_path, config=config) as server:
                assert wait_for(lambda: 'runtime.memory.heapUsed' in server.log(), timeout=5)
                time.sleep(0.1)
                log = server.log()
            events = re.findall(r'"event":"(runtime\.memory\.\w+)"', log)
            assert events[:3] == ['runtime.memory.rss', 'runtime.memory.heapTotal', 'runtime.memory.heapUsed']
