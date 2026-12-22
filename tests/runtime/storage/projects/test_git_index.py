"""Ported specs for the git commands of the projects (`projects/git/index.js`).

Upstreams: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/projects/
git/index_spec.js` and `projects/index_spec.js` (v5.0.12), which share the `describe` title. The
upstream specs stub `exec.run`. Here `pnex_flow.Git` runs a test double of `git` that records its
arguments. The storage puts `-c credential.helper=` before the arguments of each command.
"""

import pytest

from tests import *


def _args(call):
    assert call['args'][:2] == ['-c', 'credential.helper=']
    return call['args'][2:]


@pytest.fixture
def project(tmp_path):
    path = tmp_path / 'project'
    path.mkdir()
    return path


@pytest.mark.describe('storage/localfilesystem/projects/git/index')
class TestGitIndex:

    @pytest.mark.describe('isUnmerged')
    class TestIsUnmerged:

        @pytest.mark.it('lists the unmerged index entries for the file')
        def test_lists(self, fake_program, project):
            git, calls = fake_program([''])
            pnex_flow.Git(git).is_unmerged(str(project), 'flows.json')
            assert len(calls()) == 1
            assert 'ls-files' in _args(calls()[0])
            assert '-u' in _args(calls()[0])
            assert calls()[0]['cwd'] == str(project)

        @pytest.mark.it('passes the file as a literal pathspec')
        def test_literal(self, fake_program, project):
            git, calls = fake_program([''])
            pnex_flow.Git(git).is_unmerged(str(project), '*')
            args = _args(calls()[0])
            assert '--' in args
            assert ':(literal)*' in args
            assert '*' not in args

        @pytest.mark.it('reports a conflict when the file has unmerged entries')
        def test_conflict(self, fake_program, project):
            git, _ = fake_program([
                "100644 df967b96a579e45a18b8251732d16804b2e56a55 1\tflows.json\n"
                "100644 b19a1e93bec1317dc6097229e12afaffbfa74dc2 2\tflows.json\n"
                "100644 950b81b7eee953d050aa05a641f8e056c85dd1bd 3\tflows.json\n"])
            assert pnex_flow.Git(git).is_unmerged(str(project), 'flows.json') is True

        @pytest.mark.it('reports no conflict when there are no unmerged entries')
        def test_no_conflict(self, fake_program, project):
            git, _ = fake_program(['\n'])
            assert pnex_flow.Git(git).is_unmerged(str(project), 'flows.json') is False

        @pytest.mark.it('rejects a file name that would be parsed as an option')
        def test_option(self, fake_program, project):
            git, calls = fake_program([''])
            with pytest.raises(pnex_flow.StorageError, match='file path must not start with'):
                pnex_flow.Git(git).is_unmerged(str(project), '--upload-pack=evil')
            assert calls() == []

    @pytest.mark.it('allows git index stage selectors when reading conflicted files')
    def test_stage_selectors(self, fake_program, project):
        git, calls = fake_program(['content'])
        assert pnex_flow.Git(git).get_file(str(project), 'flows.json', ':1') == 'content'
        assert len(calls()) == 1
        assert 'show' in _args(calls()[0])
        assert ':1:flows.json' in _args(calls()[0])

    @pytest.mark.it('continues to reject invalid treeish values when reading files')
    def test_invalid_treeish(self, fake_program, project):
        git, calls = fake_program(['content'])
        with pytest.raises(pnex_flow.StorageError, match='treeish is not a valid git revision'):
            pnex_flow.Git(git).get_file(str(project), 'flows.json', '--upload-pack=evil')
        assert calls() == []

    @pytest.mark.it('allows limited revision expressions when reading files')
    def test_revision_expressions(self, fake_program, project):
        git, calls = fake_program(['content'])
        assert pnex_flow.Git(git).get_file(str(project), 'flows.json', 'abc123~1') == 'content'
        assert len(calls()) == 1
        assert 'show' in _args(calls()[0])
        assert 'abc123~1:flows.json' in _args(calls()[0])

    @pytest.mark.it('allows limited revision expressions for commit history pagination')
    def test_pagination(self, fake_program, project):
        git, calls = fake_program(['10', ''])
        result = pnex_flow.Git(git).get_commits(str(project), 20, 'abc123~1')
        assert result['before'] == 'abc123~1'
        assert 'abc123~1' in _args(calls()[1])

    @pytest.mark.describe('getRemotes')
    class TestGetRemotes:

        @pytest.mark.it('does not modify Object.prototype with unsafe remote names')
        def test_unsafe_names(self, fake_program, project):
            git, _ = fake_program(["__proto__\thttps://example.com/a.git (fetch)\n"
                                   "__proto__\thttps://example.com/a.git (push)\n"
                                   "constructor\thttps://example.com/b.git (fetch)\n"
                                   "origin\thttps://example.com/c.git (fetch)"])
            remotes = pnex_flow.Git(git).get_remotes(str(project))
            assert {name: remote["fetch"] for name, remote in remotes.items()} == {
                "__proto__": "https://example.com/a.git", "constructor": "https://example.com/b.git",
                "origin": "https://example.com/c.git"}

    @pytest.mark.describe('addRemote')
    class TestAddRemote:

        @pytest.mark.it('rejects unsafe remote names')
        def test_unsafe_names(self, fake_program, project):
            git, calls = fake_program([''])
            for name in ("__proto__", "constructor", "prototype"):
                with pytest.raises(pnex_flow.StorageError, match='is not a valid remote name'):
                    pnex_flow.Git(git).add_remote(str(project), name, 'https://example.com/a.git')
            assert calls() == []
