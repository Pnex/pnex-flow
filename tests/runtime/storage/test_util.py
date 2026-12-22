"""Ported specs for the file helpers of the `localfilesystem` storage (`localfilesystem/util.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/util_spec.js`
(v5.0.12). `writeFile` writes a temporary file, syncs it and renames it, one write of a file at a
time. Upstream queues the three writes in their call order. Here three threads write at once:
the file holds one complete write at the end, and no temporary file stays.
"""

import os
import sys

import pytest

from tests import *

posix_only = pytest.mark.skipif(sys.platform == 'win32', reason='Windows has no POSIX file modes, and a symbolic '
                                                                'link needs a privilege there (upstream skips too)')


@pytest.mark.describe('storage/localfilesystem/util')
class TestUtil:

    @pytest.mark.describe('writeFile')
    class TestWriteFile:

        @pytest.mark.it('manages concurrent calls to modify the same file')
        def test_concurrent(self, tmp_path):
            test_file = tmp_path / 'foo.txt'
            contents = [f'update-{i}' for i in range(3)]
            pnex_flow.storage_write_file_concurrently(str(test_file), contents)
            assert test_file.read_text() in contents
            assert not (tmp_path / 'foo.txt.$$$').exists()
            pnex_flow.storage_write_file(str(test_file), 'update-3')
            assert test_file.read_text() == 'update-3'

        @posix_only
        @pytest.mark.it('does not write through a symlinked temp file')
        def test_symlinked_temp_file(self, tmp_path):
            test_file, target = tmp_path / 'flows.json', tmp_path / 'target.txt'
            target.write_text('original')
            (tmp_path / 'flows.json.$$$').symlink_to(target)
            pnex_flow.storage_write_file(str(test_file), 'new content')
            assert target.read_text() == 'original'
            assert test_file.read_text() == 'new content'
            assert not test_file.is_symlink()

        @posix_only
        @pytest.mark.it('creates files readable only by the owner')
        def test_owner_only(self, tmp_path):
            test_file = tmp_path / '.sessions.json'
            umask = os.umask(0o022)
            try:
                pnex_flow.storage_write_file(str(test_file), '{}')
            finally:
                os.umask(umask)
            assert test_file.stat().st_mode & 0o777 == 0o600

        @posix_only
        @pytest.mark.it('restricts the mode of an existing file and its backup')
        def test_existing_file_and_backup(self, tmp_path):
            test_file, backup = tmp_path / 'flows_cred.json', tmp_path / '.flows_cred.json.backup'
            test_file.write_text('original')
            test_file.chmod(0o644)
            pnex_flow.storage_write_file(str(test_file), 'new content', str(backup))
            assert backup.read_text() == 'original'
            assert test_file.stat().st_mode & 0o777 == 0o600
            assert backup.stat().st_mode & 0o777 == 0o600

    @pytest.mark.describe('parseJSON')
    class TestParseJson:

        @pytest.mark.it('returns parsed JSON')
        def test_parse(self):
            assert pnex_flow.storage_parse_json('{"a":123}') == {"a": 123}

        @pytest.mark.it('ignores BOM character')
        def test_bom(self):
            assert pnex_flow.storage_parse_json('﻿{"a":123}') == {"a": 123}
