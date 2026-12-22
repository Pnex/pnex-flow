"""Ported specs for a project (`projects/Project.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/projects/
Project_spec.js` (v5.0.12). The tests drive `pnex_flow.Project` on a real git repository in the
middle of a merge, as upstream does.
"""

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

from tests import *
from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)


class Fixture:
    def __init__(self, user_dir):
        self.user_dir = user_dir
        self.projects_dir = user_dir / 'projects'
        self.dir = self.projects_dir / 'test-project'
        self.dir.mkdir(parents=True)
        self.env = {**os.environ, 'HOME': str(user_dir), 'USERPROFILE': str(user_dir),
                    'GIT_CONFIG_NOSYSTEM': '1', 'GIT_TERMINAL_PROMPT': '0'}

    def git(self, *args, check=True):
        return subprocess.run(['git', *args], cwd=self.dir, env=self.env, check=check, capture_output=True,
                              text=True).stdout

    def write(self, name, content):
        (self.dir / name).write_text(content)

    def read(self, name):
        return (self.dir / name).read_text()

    def unmerged(self):
        return [line for line in self.git('diff', '--name-only', '--diff-filter=U').split('\n') if line]


@pytest.fixture
def fx(user_dir):
    f = Fixture(user_dir)
    f.git('init', '-q')
    f.git('config', 'user.email', 'nodered@example.com')
    f.git('config', 'user.name', 'Node-RED Test')
    f.git('config', 'commit.gpgsign', 'false')
    for name in ['flows.json', '.gitignore', 'package.json']:
        f.write(name, 'base\n')
    f.git('add', '-A')
    f.git('commit', '-q', '-m', 'initial')
    main = f.git('rev-parse', '--abbrev-ref', 'HEAD').strip()
    f.git('checkout', '-q', '-b', 'other')
    f.write('flows.json', 'theirs\n')
    f.write('.gitignore', 'theirs\n')
    f.git('commit', '-q', '-a', '-m', 'theirs')
    f.git('checkout', '-q', main)
    f.write('flows.json', 'ours\n')
    f.write('.gitignore', 'ours\n')
    f.git('commit', '-q', '-a', '-m', 'ours')
    f.write('package.json', 'modified\n')
    assert subprocess.run(['git', 'merge', 'other'], cwd=f.dir, env=f.env, capture_output=True).returncode != 0
    assert f.unmerged() == ['.gitignore', 'flows.json']
    f.project = pnex_flow.Project.load(str(user_dir), str(f.dir))
    return f


def _rejects(fx, file, message='Invalid file name', code=None):
    with pytest.raises(pnex_flow.StorageError) as e:
        fx.project.resolve_merge(file, 'hacked\n')
    if code:
        assert e.value.code == code
    else:
        assert e.value.message == message


@pytest.mark.describe('storage/localfilesystem/projects/Project')
class TestProject:

    @pytest.mark.describe('resolveMerge')
    class TestResolveMerge:

        @pytest.mark.it('writes the provided content and stages the file')
        def test_content(self, fx):
            fx.project.resolve_merge('flows.json', 'resolved\n')
            assert fx.read('flows.json') == 'resolved\n'
            assert fx.unmerged() == ['.gitignore']
            assert fx.git('status', '--porcelain', '--', 'flows.json').startswith('M ')

        @pytest.mark.it('applies the selected side of each conflict block')
        def test_side_a(self, fx):
            fx.project.resolve_merge('flows.json', {"1": {"selection": "A", "separator": 3, "changeEnd": 5}})
            assert fx.read('flows.json') == 'ours\n'
            assert fx.unmerged() == ['.gitignore']

        @pytest.mark.it('applies the other side of each conflict block')
        def test_side_b(self, fx):
            fx.project.resolve_merge('flows.json', {"1": {"selection": "B", "separator": 3, "changeEnd": 5}})
            assert fx.read('flows.json') == 'theirs\n'

        @pytest.mark.it('resolves a conflicted dot-file whose name begins with .git')
        def test_dot_git_file(self, fx):
            fx.project.resolve_merge('.gitignore', 'resolved\n')
            assert fx.read('.gitignore') == 'resolved\n'
            assert fx.unmerged() == ['flows.json']

        @pytest.mark.it('rejects a file outside the project directory')
        def test_outside(self, fx):
            _rejects(fx, '../escaped.json')
            assert not (fx.projects_dir / 'escaped.json').exists()

        @pytest.mark.it("rejects a file inside the project's .git directory")
        def test_git_dir(self, fx):
            before = (fx.dir / '.git' / 'config').read_text()
            for file in ['.git/config', '.git/hooks/pre-commit', 'subdir/../.git/config']:
                _rejects(fx, file)
            assert (fx.dir / '.git' / 'config').read_text() == before

        @pytest.mark.it('rejects a file inside a nested .git directory')
        def test_nested_git_dir(self, fx):
            _rejects(fx, 'subdir/.git/config')
            assert not (fx.dir / 'subdir').exists()

        @pytest.mark.it('rejects a file that is not in conflict')
        def test_not_in_conflict(self, fx):
            _rejects(fx, 'package.json', code='git_file_not_unmerged')
            assert fx.read('package.json') == 'modified\n'

        @pytest.mark.it('rejects a file name that git would treat as a pathspec pattern')
        def test_pathspec(self, fx):
            _rejects(fx, '*', code='git_file_not_unmerged')
            assert not (fx.dir / '*').exists()
            assert fx.unmerged() == ['.gitignore', 'flows.json']

        @pytest.mark.it('rejects when the project is not in a merge conflict state')
        def test_not_merging(self, fx):
            fx.project.resolve_merge('flows.json', 'resolved\n')
            fx.project.resolve_merge('.gitignore', 'resolved\n')
            fx.git('commit', '-q', '-m', 'merged')
            assert fx.unmerged() == []
            _rejects(fx, 'flows.json', code='git_not_merging')
            assert fx.read('flows.json') == 'resolved\n'


@pytest.fixture
def load_project(user_dir):
    """Write a project whose `package.json` has these settings, and load it."""
    def make(**settings):
        project = user_dir / 'projects' / 'test-project'
        project.mkdir(parents=True)
        (project / 'README.md').write_text('# test\n')
        (project / 'package.json').write_text(json.dumps({"name": "test-project", "node-red": {"settings": settings}}))
        loaded = pnex_flow.Project.load(str(user_dir), str(project))
        return project, loaded.flow_file(), loaded.credentials_file()
    return make


def _path(value):
    return None if value is None else Path(value)


@pytest.mark.describe('storage/localfilesystem/projects/Project')
class TestProjectLoad:

    @pytest.mark.describe('load')
    class TestLoad:

        @pytest.mark.it('uses flow and credentials files inside the project')
        def test_files_inside(self, load_project):
            project, flow, creds = load_project(flowFile='flows.json', credentialsFile='flows_cred.json')
            assert _path(flow) == project / 'flows.json'
            assert _path(creds) == project / 'flows_cred.json'

        @pytest.mark.it('uses flow and credentials files in a subdirectory of the project')
        def test_files_in_a_subdirectory(self, load_project):
            project, flow, creds = load_project(flowFile='sub/flows.json', credentialsFile='sub/flows_cred.json')
            assert _path(flow) == project / 'sub' / 'flows.json'
            assert _path(creds) == project / 'sub' / 'flows_cred.json'

        @pytest.mark.it('ignores a flow file outside the project directory')
        def test_flow_outside(self, load_project):
            project, flow, creds = load_project(flowFile='../../settings.js', credentialsFile='flows_cred.json')
            assert flow is None
            assert _path(creds) == project / 'flows_cred.json'

        @pytest.mark.it('ignores a credentials file outside the project directory')
        def test_credentials_outside(self, load_project):
            project, flow, creds = load_project(flowFile='flows.json', credentialsFile='../../settings_cred.json')
            assert _path(flow) == project / 'flows.json'
            assert creds is None

        @pytest.mark.it('ignores files that resolve outside the project via a subdirectory')
        def test_outside_via_a_subdirectory(self, load_project):
            _, flow, creds = load_project(flowFile='sub/../../flows.json', credentialsFile='sub/../../../flows_cred.json')
            assert flow is None and creds is None

        @pytest.mark.it('ignores flow and credentials files that are not strings')
        def test_not_strings(self, load_project):
            _, flow, creds = load_project(flowFile=123, credentialsFile={"a": 1})
            assert flow is None and creds is None


MANUAL = {"editorTheme": {"projects": {"workflow": {"mode": "manual"}}}}


@pytest.fixture
def bare(user_dir):
    """A project with a `package.json` and `inside.txt`, not a git repository: `load()` loads it."""
    class Bare:
        outside = user_dir / 'secret.txt'
        dir = user_dir / 'projects' / 'test-project'

        def load(self, settings=None):
            return pnex_flow.Project.load(str(user_dir), str(self.dir), settings)

    Bare.dir.mkdir(parents=True)
    Bare.outside.write_text('secret')
    (Bare.dir / 'package.json').write_text('{"name": "test-project"}')
    (Bare.dir / 'inside.txt').write_text('inside')
    return Bare()


def _coded(code):
    """A `StorageError` with this code."""
    return pytest.raises(pnex_flow.StorageError, check=lambda e: e.code == code)


@pytest.mark.skipif(sys.platform == 'win32', reason='a symbolic link needs a privilege on Windows (upstream skips too)')
@pytest.mark.describe('storage/localfilesystem/projects/Project')
class TestProjectSymlinks:

    @pytest.mark.describe('symlinks')
    class TestSymlinks:

        @pytest.mark.it('reads files and symlinks that stay inside the project')
        def test_inside(self, bare):
            (bare.dir / 'sub').mkdir()
            (bare.dir / 'link.txt').symlink_to('inside.txt')
            (bare.dir / 'sub' / 'link.txt').symlink_to('../inside.txt')
            project = bare.load()
            for name in ('inside.txt', 'link.txt', 'sub/link.txt'):
                assert project.get_file(name, '_') == 'inside'

        @pytest.mark.it('rejects reading a symlink that leads outside the project')
        def test_outside(self, bare):
            (bare.dir / 'relative-link.txt').symlink_to('../../secret.txt')
            (bare.dir / 'absolute-link.txt').symlink_to(bare.outside)
            project = bare.load()
            for name in ('relative-link.txt', 'absolute-link.txt'):
                with _coded('invalid_file_name'):
                    project.get_file(name, '_')

        @pytest.mark.it('rejects reading through a symlinked directory that leads outside the project')
        def test_outside_directory(self, bare):
            (bare.dir / 'dir-link').symlink_to('../..')
            with _coded('invalid_file_name'):
                bare.load().get_file('dir-link/secret.txt', '_')

        @pytest.mark.it('rejects a dangling symlink')
        def test_dangling(self, bare):
            missing = bare.outside.with_name('does-not-exist.txt')
            (bare.dir / 'dangling.txt').symlink_to(missing)
            with _coded('invalid_file_name'):
                bare.load().check_file('dangling.txt')
            assert not missing.exists()

        @pytest.mark.it('allows files that do not exist yet')
        def test_new_file(self, bare):
            assert Path(bare.load().check_file(str(bare.dir / 'new.json'))) == bare.dir.resolve() / 'new.json'

        @pytest.mark.it('does not load a README.md that leads outside the project')
        def test_readme(self, bare):
            (bare.dir / 'README.md').symlink_to('../../secret.txt')
            assert bare.load().export()['description'] == ''

        @pytest.mark.it('does not load a package.json that leads outside the project')
        def test_package(self, bare):
            bare.outside.write_text('{"name": "secret", "description": "secret"}')
            (bare.dir / 'package.json').unlink()
            (bare.dir / 'package.json').symlink_to('../../secret.txt')
            assert bare.load().export().get('summary') is None

        @pytest.mark.describe('writing project files')
        class TestWriting:

            @pytest.fixture
            def outside(self, bare):
                path = bare.outside.with_name('outside')
                path.mkdir()
                (bare.dir / 'dir-link').symlink_to(path)
                return path

            @staticmethod
            def _rejects_update(bare, files, message):
                with pytest.raises(pnex_flow.StorageError) as e:
                    bare.load().update({"files": files})
                assert e.value.message == message

            @pytest.mark.it('rejects initialising flow files through a symlinked directory')
            def test_initialise(self, bare, outside):
                with _coded('invalid_file_name'):
                    bare.load().initialise(
                        {"files": {"flow": "dir-link/flows.json", "credentials": "dir-link/flows_cred.json"}})
                assert list(outside.iterdir()) == []

            @pytest.mark.it('rejects updating the package file through a symlinked directory')
            def test_package(self, bare, outside):
                self._rejects_update(bare, {"package": "dir-link/package.json"},
                                     "Invalid package file: dir-link/package.json")
                assert list(outside.iterdir()) == []

            @pytest.mark.it('rejects updating the flow file through a symlinked directory')
            def test_flow(self, bare, outside):
                self._rejects_update(bare, {"flow": "dir-link/flows.json"}, "Invalid flow file: dir-link/flows.json")

            @pytest.mark.it('rejects updating the credentials file through a symlinked directory')
            def test_credentials(self, bare, outside):
                self._rejects_update(bare, {"credentials": "dir-link/flows_cred.json"},
                                     "Invalid credentials file: dir-link/flows_cred.json")

            @pytest.mark.it('does not write a README.md through a symlinked project root')
            def test_readme_outside(self, bare, outside):
                (outside / 'package.json').write_text('{"name": "test-project"}')
                (outside / 'README.md').write_text('original')
                settings = {**MANUAL, "projects": {"projects": {"test-project": {"rootPath": "dir-link/"}}}}
                bare.load(settings).update({"description": "changed"})
                assert (outside / 'README.md').read_text() == 'original'

            @pytest.mark.it('writes a README.md inside the project')
            def test_readme_inside(self, bare, outside):
                (bare.dir / 'README.md').write_text('original')
                bare.load(MANUAL).update({"description": "changed"})
                assert (bare.dir / 'README.md').read_text() == 'changed'


UNSAFE = ("__proto__", "constructor", "prototype")


@pytest.mark.describe('storage/localfilesystem/projects/Project')
class TestProjectNames:

    @pytest.mark.describe('project names')
    class TestNames:

        @pytest.fixture
        def server(self, tmp_path):
            settings = {"editorTheme": {"projects": {"enabled": True}}}
            with RedServer(tmp_path / 'server', settings=settings) as srv:
                yield srv

        @staticmethod
        def _load(user_dir, path):
            path.mkdir(parents=True, exist_ok=True)
            return pnex_flow.Project.load(str(user_dir), str(path))

        @pytest.mark.it('rejects loading a project with an unsafe name')
        def test_load_unsafe(self, user_dir):
            for name in UNSAFE:
                with _coded('invalid_project_name'):
                    self._load(user_dir, user_dir / 'projects' / name)

        @pytest.mark.it('rejects creating a project with an unsafe name')
        def test_create_unsafe(self, server):
            before = sorted((server.user_dir / 'projects').rglob('*'))
            for name in [*UNSAFE, *(f'sub/{name}' for name in UNSAFE)]:
                res = server.post('/projects', {"name": name})
                assert (res.status, res.json()['code']) == (400, 'invalid_project_name'), name
            assert sorted((server.user_dir / 'projects').rglob('*')) == before

        @pytest.mark.it('rejects creating a project with a path sensitive name')
        def test_create_path_sensitive(self, server):
            before = sorted(server.user_dir.parent.rglob('*'))
            for name in [".", "..", "../escape", "a/../b", "a/./b", "a//b", "a/", "/abs", "a\\..\\..\\b", "a\0b", "a\nb"]:
                res = server.post('/projects', {"name": name})
                assert (res.status, res.json()['code']) == (400, 'invalid_project_name'), name
            assert sorted(server.user_dir.parent.rglob('*')) == before

        @pytest.mark.it('loads projects with valid names')
        def test_load_valid(self, user_dir):
            names = ["my-project", "my_project", "Project1", "my.project", "my project", "sub/nested"]
            if sys.platform != 'win32':
                names.append("my:project")
            for name in names:
                assert self._load(user_dir, user_dir / 'projects' / name).name() == name.split('/')[-1]

        @pytest.mark.it('rejects loading a project that is not inside the projects directory')
        def test_load_outside(self, user_dir):
            projects = user_dir / 'projects'
            (projects / 'sub').mkdir(parents=True)
            for path in [user_dir, projects / '..', projects / 'sub' / '..' / '..', projects,
                         projects / 'sub' / '__proto__']:
                with _coded('invalid_project_name'):
                    self._load(user_dir, path)

        @pytest.mark.it('rejects deleting a project that is not inside the projects directory')
        def test_delete_outside(self, server):
            for name in ('%2E%2E', '%2E%2E%2Fprojects', '%2E'):
                assert server.delete(f'/projects/{name}').status in (400, 404)
            assert (server.user_dir / 'projects').is_dir()

        @pytest.mark.it('rejects deleting a project with an unsafe name')
        def test_delete_unsafe(self, server):
            path = server.user_dir / 'projects' / '__proto__'
            path.mkdir()
            res = server.delete('/projects/__proto__')
            assert (res.status, res.json()['code']) == (400, 'invalid_project_name')
            assert path.is_dir()

    @pytest.mark.describe('update remotes')
    class TestUpdateRemotes:

        @pytest.mark.it('does not leave a rejection unhandled when adding a remote that already exists')
        def test_existing_remote(self, user_dir):
            f = Fixture(user_dir)
            f.git('init', '-q')
            f.git('remote', 'add', 'origin', 'http://example.com/existing.git')
            f.write('package.json', json.dumps({"name": "test-project", "node-red": {"settings": {}}}))
            project = pnex_flow.Project.load(str(user_dir), str(f.dir), MANUAL)
            project.update({"git": {"remotes": {"origin": {"url": "http://example.com/other.git"}}}})
            assert f.git('remote', 'get-url', 'origin').strip() == 'http://example.com/existing.git'
