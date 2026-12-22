"""Ported specs for the diagnostics part of the runtime API (`api/diagnostics.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/diagnostics_spec.js` (v5.0.12).
The upstream spec gives `diagnostics.get` stubbed settings. Here the real server builds the
report of `GET /diagnostics` from its `[web]` table and its configuration. PNeX Flow has no
Node.js: the `nodejs` part of the report tells the version of PNeX Flow and the memory of the
process.
"""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

SETTINGS = {
    "debugMaxLength": 1111,
    "mqttReconnectTime": 321,
    "serialReconnectTime": 432,
    "socketReconnectTime": 2222,
    "socketTimeout": 3333,
    "tcpMsgQueueSize": 4444,
    "inboundWebSocketTimeout": 5555,
    "runtimeState": {"enabled": True, "ui": False},
    "adminAuth": {"type": "credentials", "users": [], "default": {"permissions": "*"}},
    "httpAdminRoot": "/admin/root/",
    "httpAdminCors": {"origin": "*"},
    "httpNodeAuth": {"user": "u", "pass": "$2a$08$LpYMefvGZ3MjAfZGzcoyR.1BcfHh4wy4NpbN.cEny5aHnWOqjKOXK"},
    "httpNodeRoot": "/node/root/",
    "httpNodeCors": {"origin": "*"},
    "httpStatic": "/var/static/",
    "httpStaticRoot": "/static/root/",
    "httpStaticCors": {"origin": "*"},
    "nodesDir": ["/var/super/secret/"],
    "editorTheme": {},
}


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    path = tmp_path_factory.mktemp('diagnostics')
    config = {"runtime": {"context": {"default": "default", "stores": {
        "default": {"provider": "memory"},
        "file": {"provider": "localfilesystem", "dir": str(path / "context-store")},
    }}}}
    with RedServer(path, settings=SETTINGS, config=config) as srv:
        yield srv


@pytest.mark.describe('runtime-api/diagnostics')
class TestRuntimeApiDiagnostics:

    @pytest.mark.describe('get')
    class TestGet:

        @pytest.mark.it('returns basic user settings')
        def test_returns_basic_user_settings(self, server):
            res = server.get('/admin/root/diagnostics')
            assert res.status == 200
            result = res.json()
            # no more than 7 keys are present in the report (avoid leakage of extra info)
            assert sorted(result) == ['intl', 'nodejs', 'os', 'report', 'runtime', 'scope', 'time']
            assert result['report'] == 'diagnostics'
            assert result['scope'] == 'basic'
            for key in ('time', 'intl', 'nodejs', 'os', 'runtime'):
                assert isinstance(result[key], dict)

            runtime = result['runtime']
            assert sorted(runtime) == ['flows', 'isStarted', 'modules', 'settings', 'version']
            assert runtime['isStarted'] is True
            assert runtime['version'] == server.get('/admin/root/settings').json()['version']
            assert isinstance(runtime['modules'], dict)
            assert 'node-red' in runtime['modules']

            settings = runtime['settings']
            assert len(settings) == 27
            assert settings['available'] is True
            assert settings['apiMaxLength'] == 'UNSET'  # deliberately not set
            assert settings['debugMaxLength'] == 1111
            assert settings['disableEditor'] is False
            assert settings['editorTheme'] == {}
            assert settings['flowFile'] == 'flows.json'
            assert settings['mqttReconnectTime'] == 321
            assert settings['serialReconnectTime'] == 432
            assert settings['socketReconnectTime'] == 2222
            assert settings['socketTimeout'] == 3333
            assert settings['tcpMsgQueueSize'] == 4444
            assert settings['inboundWebSocketTimeout'] == 5555
            assert settings['runtimeState'] == {"enabled": True, "ui": False}
            for key in ('adminAuth', 'httpAdminCors', 'httpNodeAuth', 'httpNodeCors', 'httpStatic',
                        'httpStaticCors', 'uiHost', 'uiPort', 'userDir', 'nodesDir'):
                assert settings[key] == 'SET', key
            assert settings['httpAdminRoot'] == '/admin/root/'
            assert settings['httpNodeRoot'] == '/node/root/'
            assert settings['httpStaticRoot'] == '/static/root/'
            # only the module of each store: the other fields are dropped for security
            assert settings['contextStorage'] == {"default": {"module": "memory"},
                                                  "file": {"module": "localfilesystem"}}

    @pytest.mark.describe('get - editorTheme')
    class TestGetEditorTheme:

        @pytest.mark.it('sanitises library sources')
        def test_sanitises_library_sources(self, tmp_path):
            source = {"id": "corp", "type": "node-red-library-file-store", "label": "Corp flows",
                      "path": str(tmp_path), "token": "super-duper-secret"}
            theme = {"page": {"title": "My Node-RED"}, "library": {"enabled": True, "sources": [source]}}
            with RedServer(tmp_path, settings={"editorTheme": theme}) as server:
                res = server.get('/diagnostics')
            result = res.json()['runtime']['settings']['editorTheme']
            assert result['page'] == {"title": "My Node-RED"}
            assert result['library']['enabled'] is True
            # PNeX Flow has no library source plugin: the report lists its own libraries only.
            assert [s['id'] for s in result['library']['sources']] == ['local', 'examples']
            assert 'super-duper-secret' not in res.text
