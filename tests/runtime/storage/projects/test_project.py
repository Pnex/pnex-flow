"""Ported specs for a project (`projects/Project.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/projects/
Project_spec.js` (v5.0.10). The tests drive `pnex_flow.Project` on a real git repository in the
middle of a merge, as upstream does.
"""

import json
import os
import subprocess
from pathlib import Path

import pytest

from tests import *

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
