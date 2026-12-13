"""Ported specs for the global settings of the `localfilesystem` storage
(`localfilesystem/settings.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/settings_spec.js`
(v5.0.10). The tests drive `pnex_flow.LocalFileSystem`: one `.config.<section>.json` file for each
section (`nodes`, `users`, `projects`, the rest in `runtime`).
"""

import json
import time

import pytest

from tests import *

SECTIONS = {"nodes": {"a": 1}, "users": {"b": 2}, "projects": {"c": 3}, "runtime": {"_credentialSecret": "foo"}}


def _init(user_dir):
    storage = pnex_flow.LocalFileSystem({"userDir": str(user_dir)})
    storage.init()
    return storage


def _write_sections(user_dir):
    for section, data in SECTIONS.items():
        (user_dir / f'.config.{section}.json').write_text(json.dumps(data))


@pytest.mark.describe('storage/localfilesystem/settings')
class TestSettings:

    @pytest.mark.it('should handle non-existent settings')
    def test_non_existent(self, user_dir):
        storage = _init(user_dir)
        assert not (user_dir / '.config.json').exists()
        assert storage.get_settings() == {}

    @pytest.mark.it('should migrate single config.json to multiple files')
    def test_migrate(self, user_dir):
        (user_dir / '.config.json').write_text(json.dumps(
            {"nodes": {"a": 1}, "_credentialSecret": "foo", "users": {"b": 2}, "projects": {"c": 3}}))
        _init(user_dir)
        # The old settings file stays in place.
        assert (user_dir / '.config.json').exists()
        for section, data in SECTIONS.items():
            assert json.loads((user_dir / f'.config.{section}.json').read_text()) == data

    @pytest.mark.it('should load separate settings file')
    def test_load_separate(self, user_dir):
        _write_sections(user_dir)
        assert _init(user_dir).get_settings() == {
            "nodes": {"a": 1}, "_credentialSecret": "foo", "users": {"b": 2}, "projects": {"c": 3}}

    @pytest.mark.it('should write only the files that need writing')
    def test_write_only_needed(self, user_dir):
        _write_sections(user_dir)
        before = {s: (user_dir / f'.config.{s}.json').stat().st_mtime_ns for s in SECTIONS}
        storage = _init(user_dir)
        time.sleep(0.01)
        storage.save_settings({"nodes": {"d": 4}, "_credentialSecret": "bar", "users": {"b": 2}, "projects": {"c": 3}})
        after = {s: (user_dir / f'.config.{s}.json').stat().st_mtime_ns for s in SECTIONS}
        assert after['users'] == before['users']
        assert after['projects'] == before['projects']
        assert after['nodes'] != before['nodes']
        assert after['runtime'] != before['runtime']
