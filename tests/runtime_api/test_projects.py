"""Ported specs for the runtime API of the projects (`runtime/lib/api/projects.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/projects_spec.js` (v5.0.12). The
upstream spec stubs `runtime.storage.projects`. Here each test drives the `/projects` routes of a
real server with Projects enabled: the storage runs `git` in `<userDir>/projects/<name>`, and a
local bare repository is the remote. There is no network access.

"rejects with internal error" uses a real failure of the operation: most often the project is not
the active one (`Cannot operate on inactive project`), as upstream rejects it. The error has the
status 400, as upstream sets it.

The upstream `describe` of this spec is `runtime-api/settings` (sic).
"""

import json
import os
import subprocess

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

PROJECTS = {"editorTheme": {"projects": {"enabled": True}}}
FILES = {"flow": "flow.json", "credentials": "flow_cred.json"}


def _env(tmp_path):
    home = tmp_path / 'home'
    home.mkdir(exist_ok=True)
    (home / '.gitconfig').write_text(
        '[user]\n\tname = Fred\n\temail = fred@example.com\n[init]\n\tdefaultBranch = main\n')
    return {'HOME': str(home), 'GIT_CONFIG_NOSYSTEM': '1'}


def _server(tmp_path, projects=True):
    return RedServer(tmp_path / 'user', settings=PROJECTS if projects else {}, env=_env(tmp_path))


def _git(tmp_path, *args, cwd=None):
    env = {**os.environ, **_env(tmp_path)}
    return subprocess.run(['git', *args], cwd=cwd, env=env, check=True, capture_output=True, text=True).stdout


def _create(server, name='p1', **extra):
    res = server.post('/projects', {"name": name, "summary": "A project", "files": FILES,
                                    "credentialSecret": False, **extra})
    assert res.status == 200, res.body
    return res.json()


def _bare(tmp_path, name='remote.git'):
    bare = tmp_path / name
    _git(tmp_path, 'init', '-q', '--bare', str(bare))
    return 'file://' + str(bare)


def _rejected(res, code=None):
    assert res.status == 400, res.body
    body = res.json()
    assert body['message']
    if code:
        assert body['code'] == code
    return body


def _project_dir(server, name='p1'):
    return server.user_dir / 'projects' / name


def _with_remote(server, tmp_path):
    """The active project `p1` with `origin`, a bare repository, and `main` pushed to it."""
    _create(server)
    url = _bare(tmp_path)
    assert server.post('/projects/p1/remotes', {"name": "origin", "url": url}).status == 200
    assert server.post('/projects/p1/push/origin/main?u=true').status == 204
    return url


def _remote_commit(tmp_path, url, file='README.md', text='From the remote\n'):
    clone = tmp_path / 'clone'
    _git(tmp_path, 'clone', '-q', url, str(clone))
    (clone / file).write_text(text)
    _git(tmp_path, 'commit', '-q', '-am', 'Remote change', cwd=clone)
    _git(tmp_path, 'push', '-q', 'origin', 'main', cwd=clone)


def _local_commit(server, file='README.md', text='From the project\n'):
    (_project_dir(server) / file).write_text(text)
    assert server.post(f'/projects/p1/stage/{file}').status == 200
    assert server.post('/projects/p1/commit', {"message": "Local change"}).status == 200


def _conflict(server, tmp_path):
    """`p1` in a merge conflict on `README.md`."""
    url = _with_remote(server, tmp_path)
    _remote_commit(tmp_path, url)
    _local_commit(server)
    _rejected(server.post('/projects/p1/pull'), 'git_pull_merge_conflict')


@pytest.fixture
def server(tmp_path):
    with _server(tmp_path) as srv:
        yield srv


@pytest.fixture
def project(server):
    _create(server)
    return server


@pytest.mark.describe('runtime-api/settings')
class TestRuntimeApiProjects:

    @pytest.mark.describe('available')
    class TestAvailable:

        @pytest.mark.it('resolves true if projects available')
        def test_true(self, server):
            assert server.get('/projects').status == 200

        @pytest.mark.it('resolves false if projects unavailable')
        def test_false(self, tmp_path):
            with _server(tmp_path, projects=False) as srv:
                assert srv.get('/projects').status == 404

    @pytest.mark.describe('listProjects')
    class TestListProjects:

        @pytest.mark.it('lists the projects, without an active project')
        def test_without_active(self, tmp_path):
            with _server(tmp_path) as srv:
                _create(srv, 'p1')
            # The settings forget the active project: the server starts without one.
            settings = tmp_path / 'user' / '.config.projects.json'
            data = json.loads(settings.read_text())
            del data['activeProject']
            settings.write_text(json.dumps(data))
            with _server(tmp_path) as srv:
                body = srv.get('/projects').json()
                assert body['projects'] == ['p1']
                assert 'active' not in body

        @pytest.mark.it('lists the projects, with an active project')
        def test_with_active(self, server):
            _create(server, 'p1')
            _create(server, 'p2')
            assert server.get('/projects').json() == {"projects": ['p1', 'p2'], "active": 'p2'}

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, server):
            # The projects directory is not a directory.
            projects = server.user_dir / 'projects'
            (projects / '.sshkeys').rmdir()
            projects.rmdir()
            projects.write_text('not a directory')
            _rejected(server.get('/projects'), 'ENOTDIR')

    @pytest.mark.describe('createProject')
    class TestCreateProject:

        @pytest.mark.it('create project')
        def test_create(self, server):
            body = _create(server)
            assert body['name'] == 'p1'
            assert body['summary'] == 'A project'
            assert (_project_dir(server) / '.git').is_dir()
            assert (_project_dir(server) / 'package.json').exists()

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.post('/projects', {"name": "p1", "files": FILES}), 'project_exists')

    @pytest.mark.describe('initialiseProject')
    class TestInitialiseProject:

        @pytest.mark.it('intialise project')
        def test_initialise(self, server, tmp_path):
            url = _bare(tmp_path)
            res = server.post('/projects', {"name": "empty", "git": {"remotes": {"origin": {"url": url}}}})
            assert res.status == 200, res.body
            res = server.put('/projects/empty', {"initialise": True, "files": FILES, "credentialSecret": False})
            assert res.status == 200, res.body
            assert res.json()['files']['flow'] == 'flow.json'
            assert (_project_dir(server, 'empty') / 'package.json').exists()

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.put('/projects/other', {"initialise": True, "files": FILES}))

    @pytest.mark.describe('getActiveProject')
    class TestGetActiveProject:

        @pytest.mark.it('returns active project')
        def test_returns(self, project):
            assert project.get('/settings').json()['project']['name'] == 'p1'

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, tmp_path):
            # The active project of the settings is gone: it cannot load.
            user = tmp_path / 'user'
            user.mkdir()
            (user / '.config.projects.json').write_text(json.dumps({"projects": {}, "activeProject": "gone"}))
            (user / 'projects').mkdir()
            with _server(tmp_path) as srv:
                _rejected(srv.get('/projects/gone'))
                assert 'Project not found : gone' in srv.log()

    @pytest.mark.describe('setActiveProject')
    class TestSetActiveProject:

        @pytest.mark.it('sets project if current project is unset')
        def test_unset(self, tmp_path):
            with _server(tmp_path) as srv:
                _create(srv, 'p1')
            settings = tmp_path / 'user' / '.config.projects.json'
            data = json.loads(settings.read_text())
            del data['activeProject']
            settings.write_text(json.dumps(data))
            with _server(tmp_path) as srv:
                res = srv.put('/projects/p1', {"active": True})
                assert res.status == 200
                assert res.json() == {"projects": ['p1'], "active": 'p1'}

        @pytest.mark.it('sets project if current project is different')
        def test_different(self, server):
            _create(server, 'p1')
            _create(server, 'p2')
            res = server.put('/projects/p1', {"active": True})
            assert res.json()['active'] == 'p1'
            assert server.get('/settings').json()['project']['name'] == 'p1'

        @pytest.mark.it('no-ops if current project is same')
        def test_same(self, project):
            before = project.log().count('Setting active project')
            res = project.put('/projects/p1', {"active": True})
            assert res.json()['active'] == 'p1'
            assert project.log().count('Setting active project') == before

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.put('/projects/missing', {"active": True}), 'project_not_found')

    @pytest.mark.describe('getProject')
    class TestGetProject:

        @pytest.mark.it('returns project')
        def test_returns(self, project):
            body = project.get('/projects/p1').json()
            assert body['name'] == 'p1'
            assert body['files']['flow'] == 'flow.json'

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/other'))

    @pytest.mark.describe('updateProject')
    class TestUpdateProject:

        @pytest.mark.it('updates project')
        def test_updates(self, project):
            res = project.put('/projects/p1', {"summary": "New summary"})
            assert res.status == 200
            assert res.json()['summary'] == 'New summary'
            package = json.loads((_project_dir(project) / 'package.json').read_text())
            assert package['description'] == 'New summary'

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.put('/projects/other', {"summary": "New summary"}))

    @pytest.mark.describe('deleteProject')
    class TestDeleteProject:

        @pytest.mark.it('deletes project')
        def test_deletes(self, server):
            _create(server, 'p1')
            _create(server, 'p2')
            assert server.delete('/projects/p1').status == 204
            assert server.get('/projects').json()['projects'] == ['p2']
            assert not _project_dir(server, 'p1').exists()

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.delete('/projects/p1'), 'cannot_delete_active_project')

    @pytest.mark.describe('getStatus')
    class TestGetStatus:

        @pytest.mark.it('gets status')
        def test_status(self, project):
            body = project.get('/projects/p1/status').json()
            assert body['commits'] == {"total": 1}
            assert body['branches'] == {"local": "main"}
            assert 'package.json' in body['files']

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/other/status'))

    @pytest.mark.describe('getBranches')
    class TestGetBranches:

        @pytest.mark.it('gets branches')
        def test_branches(self, project):
            branches = project.get('/projects/p1/branches').json()['branches']
            assert [b['name'] for b in branches] == ['main']
            assert branches[0]['current'] is True

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/other/branches'))

    @pytest.mark.describe('getBranchStatus')
    class TestGetBranchStatus:

        @pytest.mark.it('gets branch status')
        def test_status(self, server, tmp_path):
            _with_remote(server, tmp_path)
            _local_commit(server)
            res = server.get('/projects/p1/branches/remote/origin/main/status')
            assert res.status == 200
            assert res.json() == {"commits": {"ahead": 1, "behind": 0}}

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/p1/branches/remote/origin/main/status'))

    @pytest.mark.describe('setBranch')
    class TestSetBranch:

        @pytest.mark.it('commits')
        def test_set_branch(self, project):
            assert project.post('/projects/p1/branches', {"name": "dev", "create": True}).status == 200
            branches = project.get('/projects/p1/branches').json()['branches']
            assert [b['name'] for b in branches if b.get('current')] == ['dev']

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.post('/projects/p1/branches', {"name": "missing"}))

    @pytest.mark.describe('deleteBranch')
    class TestDeleteBranch:

        @pytest.mark.it('commits')
        def test_delete_branch(self, project):
            project.post('/projects/p1/branches', {"name": "dev", "create": True})
            project.post('/projects/p1/branches', {"name": "main"})
            assert project.delete('/projects/p1/branches/dev').status == 204
            assert [b['name'] for b in project.get('/projects/p1/branches').json()['branches']] == ['main']

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.delete('/projects/p1/branches/missing'))

    @pytest.mark.describe('commit')
    class TestCommit:

        @pytest.mark.it('commits')
        def test_commit(self, project):
            (_project_dir(project) / 'README.md').write_text('Changed\n')
            project.post('/projects/p1/stage/README.md')
            res = project.post('/projects/p1/commit', {"message": "A change"})
            assert res.status == 200
            assert res.json()['commits'] == {"total": 2}
            assert 'A change' in _git(project.user_dir.parent, 'log', '-1', '--format=%s', cwd=_project_dir(project))

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.post('/projects/other/commit', {"message": "A change"}))

    @pytest.mark.describe('getCommit')
    class TestGetCommit:

        @pytest.mark.it('gets commit')
        def test_get_commit(self, project):
            sha = project.get('/projects/p1/commits').json()['commits'][0]['sha']
            res = project.get(f'/projects/p1/commits/{sha}')
            assert res.status == 200
            assert sha in res.json()['commit']
            assert 'Create project' in res.json()['commit']

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/p1/commits/--output=x'), 'git_invalid_argument')

    @pytest.mark.describe('getCommits')
    class TestGetCommits:

        @pytest.mark.it('gets commits with default limit/before')
        def test_default(self, project):
            body = project.get('/projects/p1/commits').json()
            assert body['count'] == 1
            assert body['total'] == 1
            assert body['before'] is None
            assert body['commits'][0]['subject'] == 'Create project'

        @pytest.mark.it('gets commits with provided limit/before')
        def test_provided(self, project):
            for text in ['one\n', 'two\n']:
                _local_commit(project, text=text)
            commits = project.get('/projects/p1/commits').json()['commits']
            # `before` is the first commit of the page.
            body = project.get(f'/projects/p1/commits?limit=1&before={commits[1]["sha"]}').json()
            assert body['count'] == 1
            assert body['before'] == commits[1]['sha']
            assert body['commits'][0]['sha'] == commits[1]['sha']

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/other/commits'))

    @pytest.mark.describe('abortMerge')
    class TestAbortMerge:

        @pytest.mark.it('aborts merge')
        def test_abort(self, server, tmp_path):
            _conflict(server, tmp_path)
            assert server.get('/projects/p1/status').json()['merging'] is True
            assert server.delete('/projects/p1/merge').status == 204
            assert 'merging' not in server.get('/projects/p1/status').json()

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.delete('/projects/p1/merge'))

    @pytest.mark.describe('resolveMerge')
    class TestResolveMerge:

        @pytest.mark.it('resolves merge')
        def test_resolve(self, server, tmp_path):
            _conflict(server, tmp_path)
            res = server.post('/projects/p1/resolve/README.md', {"resolutions": "Resolved\n"})
            assert res.status == 204
            assert (_project_dir(server) / 'README.md').read_text() == 'Resolved\n'
            status = server.get('/projects/p1/status').json()
            assert status['files']['README.md']['status'] == 'M '

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            res = project.post('/projects/p1/resolve/README.md', {"resolutions": "Resolved\n"})
            _rejected(res, 'git_not_merging')

    @pytest.mark.describe('getFiles')
    class TestGetFiles:

        @pytest.mark.it('gets files')
        def test_files(self, project):
            files = project.get('/projects/p1/files').json()
            assert set(files) == {'.gitignore', 'README.md', 'flow.json', 'flow_cred.json', 'package.json'}

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/other/files'))

    @pytest.mark.describe('getFile')
    class TestGetFile:

        @pytest.mark.it('gets file')
        def test_file(self, project):
            res = project.get('/projects/p1/files/HEAD/.gitignore')
            assert res.json() == {"content": "*.backup"}

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/p1/files/HEAD/missing.txt'))

    @pytest.mark.describe('stageFile')
    class TestStageFile:

        @pytest.mark.it('stages a file')
        def test_stage(self, project):
            (_project_dir(project) / 'README.md').write_text('Changed\n')
            res = project.post('/projects/p1/stage/README.md')
            assert res.json()['files']['README.md']['status'] == 'M '

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.post('/projects/other/stage/README.md'))

    @pytest.mark.describe('unstageFile')
    class TestUnstageFile:

        @pytest.mark.it('unstages a file')
        def test_unstage(self, project):
            (_project_dir(project) / 'README.md').write_text('Changed\n')
            project.post('/projects/p1/stage/README.md')
            res = project.delete('/projects/p1/stage/README.md')
            assert res.json()['files']['README.md']['status'] == ' M'

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.delete('/projects/other/stage/README.md'))

    @pytest.mark.describe('revertFile')
    class TestRevertFile:

        @pytest.mark.it('reverts a file')
        def test_revert(self, project):
            readme = _project_dir(project) / 'README.md'
            original = readme.read_text()
            readme.write_text('Changed\n')
            assert project.delete('/projects/p1/files/_/README.md').status == 204
            assert readme.read_text() == original

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.delete('/projects/other/files/_/README.md'))

    @pytest.mark.describe('getFileDiff')
    class TestGetFileDiff:

        @pytest.mark.it('gets file diff')
        def test_diff(self, project):
            (_project_dir(project) / '.gitignore').write_text('*.backup\n*.tmp\n')
            diff = project.get('/projects/p1/diff/tree/.gitignore').json()['diff']
            assert '+*.tmp' in diff

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/other/diff/tree/.gitignore'))

    @pytest.mark.describe('getRemotes')
    class TestGetRemotes:

        @pytest.mark.it('gets remotes')
        def test_remotes(self, server, tmp_path):
            url = _with_remote(server, tmp_path)
            body = server.get('/projects/p1/remotes').json()
            assert body == {"remotes": [{"name": "origin", "fetch": url, "push": url}]}

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.get('/projects/other/remotes'))

    @pytest.mark.describe('addRemote')
    class TestAddRemote:

        @pytest.mark.it('adds a remote')
        def test_add(self, project, tmp_path):
            url = _bare(tmp_path)
            res = project.post('/projects/p1/remotes', {"name": "origin", "url": url})
            assert res.status == 200
            assert res.json()['remotes'][0]['name'] == 'origin'

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            res = project.post('/projects/p1/remotes', {"name": "origin", "url": "--upload-pack=touch x"})
            _rejected(res, 'git_invalid_argument')

    @pytest.mark.describe('removeRemote')
    class TestRemoveRemote:

        @pytest.mark.it('removes a remote')
        def test_remove(self, server, tmp_path):
            _with_remote(server, tmp_path)
            res = server.delete('/projects/p1/remotes/origin')
            assert res.status == 200
            assert res.json() == {"remotes": []}

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.delete('/projects/p1/remotes/missing'))

    @pytest.mark.describe('updateRemote')
    class TestUpdateRemote:

        @pytest.mark.it('updates a remote')
        def test_update(self, server, tmp_path):
            _with_remote(server, tmp_path)
            res = server.put('/projects/p1/remotes/origin', {"auth": {"username": "fred", "password": "secret"}})
            assert res.status == 204
            # The credentials stay in memory: they are never written to the project.
            assert 'secret' not in (_project_dir(server) / '.git' / 'config').read_text()

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.put('/projects/other/remotes/origin', {"auth": {"username": "fred"}}))

    @pytest.mark.describe('pull')
    class TestPull:

        @pytest.mark.it('pulls')
        def test_pull(self, server, tmp_path):
            url = _with_remote(server, tmp_path)
            _remote_commit(tmp_path, url)
            assert server.post('/projects/p1/pull').status == 204
            assert (_project_dir(server) / 'README.md').read_text() == 'From the remote\n'

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.post('/projects/p1/pull'))

    @pytest.mark.describe('push')
    class TestPush:

        @pytest.mark.it('pulls')
        def test_push(self, server, tmp_path):
            _with_remote(server, tmp_path)
            _local_commit(server)
            assert server.post('/projects/p1/push').status == 204
            log = _git(tmp_path, 'log', '-1', '--format=%s', 'main', cwd=tmp_path / 'remote.git')
            assert log.strip() == 'Local change'

        @pytest.mark.it('rejects with internal error')
        def test_rejects(self, project):
            _rejected(project.post('/projects/p1/push/missing/main'))


# Not upstream specs: bugs that Node-RED 5.0.12 still has (`docs/journal/2026-12-30-upstream-issues.md`).
def test_6241_a_commit_text_can_start_with_a_hyphen(server, tmp_path):
    _create(server)
    (_project_dir(server) / 'README.md').write_text('New\n')
    assert server.post('/projects/p1/stage/README.md').status == 200
    res = server.post('/projects/p1/commit', {"message": "- one\n- two"})
    assert res.status == 200, res.body
    assert _git(tmp_path, 'log', '-1', '--format=%B', cwd=_project_dir(server)).strip() == '- one\n- two'


def test_6014_a_conflict_has_no_base_section(server, tmp_path):
    with (tmp_path / 'home' / '.gitconfig').open('a') as config:
        config.write('[merge]\n\tconflictStyle = diff3\n')
    _conflict(server, tmp_path)
    text = (_project_dir(server) / 'README.md').read_text()
    assert '<<<<<<<' in text and '|||||||' not in text
