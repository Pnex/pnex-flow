"""Ported spec for the project routes of the editor (`editor/projects.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/projects_spec.js`
(v5.0.12). Upstream has one placeholder, `it.skip("NEEDS TESTS WRITING")`. Here the placeholder
checks what the routes themselves do (the runtime functions they call are covered by
`tests/runtime_api/test_projects.py`): a 404 without Projects, `invalid_request` for a `PUT` with
no known property, and the refusal of a remote URL that holds a user name and a password.
"""


import subprocess
import time

import pytest

from tests.editor_api import RedServer, wait_for

pytestmark = pytest.mark.timeout(60)


def _server(tmp_path, projects=True):
    home = tmp_path / 'home'
    home.mkdir(parents=True, exist_ok=True)
    (home / '.gitconfig').write_text('[user]\n\tname = Fred\n\temail = fred@example.com\n')
    settings = {"editorTheme": {"projects": {"enabled": True}}} if projects else {}
    return RedServer(tmp_path / 'user', settings=settings, env={'HOME': str(home), 'GIT_CONFIG_NOSYSTEM': '1'})


@pytest.mark.describe('api/editor/projects')
class TestEditorProjects:

    @pytest.mark.it('NEEDS TESTS WRITING')
    def test_routes(self, tmp_path):
        with _server(tmp_path / 'off', projects=False) as server:
            assert server.get('/projects').status == 404
            assert server.get('/projects/p1/status').status == 404
        with _server(tmp_path / 'on') as server:
            res = server.post('/projects', {"name": "p1", "files": {"flow": "flow.json"}, "credentialSecret": False})
            assert res.status == 200
            res = server.put('/projects/p1', {"other": 1})
            assert res.status == 400
            assert res.json() == {"error": "unexpected_error", "message": "invalid_request"}
            res = server.post('/projects/p1/remotes', {"name": "origin", "url": "https://fred:secret@example.com/r.git"})
            assert res.status == 400
            assert res.json() == {"error": "unexpected_error",
                                  "message": "Git http url must not include username/password"}
            assert server.get('/projects/p1/remotes').json() == {"remotes": []}


@pytest.mark.describe('projects and the runtime')
class TestProjectsRuntime:

    @pytest.mark.it('starts the flows of the project only, and refuses a deploy during a merge')
    def test_start_and_merge(self, tmp_path):
        with _server(tmp_path) as server:
            res = server.post('/projects', {"name": "p1", "files": {"flow": "flow.json"}, "credentialSecret": False})
            assert res.status == 200
            assert server.post('/flows', [{"id": "f1", "type": "tab", "label": "of the project"}]).status == 204

        with _server(tmp_path) as server:
            assert wait_for(lambda: 'Started flows' in server.log(), timeout=10)
            time.sleep(1)
            assert server.log().count('Started flows') == 1
            assert 'already started' not in server.log()
            assert [n['id'] for n in server.get('/flows').json()] == ['f1']

            project = server.user_dir / 'projects' / 'p1'
            head = subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=project, capture_output=True, text=True, check=True)
            (project / '.git' / 'MERGE_HEAD').write_text(head.stdout)
            assert server.get('/projects/p1/status').json()['merging'] is True
            v2 = {'Node-RED-API-Version': 'v2'}
            rev = server.get('/flows', v2).json()['rev']
            res = server.post('/flows', [{"id": "f2", "type": "tab", "label": "other"}])
            assert res.status == 400
            assert res.json()['code'] == 'git_merge_conflict'
            assert server.get('/flows', v2).json()['rev'] == rev
