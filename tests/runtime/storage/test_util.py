"""Ported specs for the file helpers of the `localfilesystem` storage (`localfilesystem/util.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/util_spec.js`
(v5.0.10). `writeFile` writes a temporary file, syncs it and renames it, one write of a file at a
time. Upstream queues the three writes in their call order. Here three threads write at once:
the file holds one complete write at the end, and no temporary file stays.
"""

import pytest

from tests import *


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

    @pytest.mark.describe('parseJSON')
    class TestParseJson:

        @pytest.mark.it('returns parsed JSON')
        def test_parse(self):
            assert pnex_flow.storage_parse_json('{"a":123}') == {"a": 123}

        @pytest.mark.it('ignores BOM character')
        def test_bom(self):
            assert pnex_flow.storage_parse_json('﻿{"a":123}') == {"a": 123}
