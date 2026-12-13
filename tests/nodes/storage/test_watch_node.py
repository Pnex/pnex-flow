"""Ported specs for the `watch` node.

Upstream: `3rd-party/node-red/test/nodes/core/storage/23-watch_spec.js` (v5.0.10).

Like upstream's `testWatch`, each test starts the flow, waits 500 ms, changes the files, and
checks one message per expected file. Duplicate messages for a file, and a change event on
`subdir` itself, are ignored as upstream does. The flow runs for a fixed time and the messages
are checked afterwards, instead of in an input handler.
"""

import asyncio
import os
import shutil
from pathlib import Path

import pytest

from tests import TEST_PNEX_FLOW_CONFIG, pnex_flow

BASE_DIR = Path(__file__).resolve().parents[2] / "resources" / "23-watch-test-dir"
_count = 0


@pytest.fixture(scope="module", autouse=True)
def base_dir():
    BASE_DIR.mkdir(parents=True, exist_ok=True)
    yield
    shutil.rmtree(BASE_DIR, ignore_errors=True)


def _prepare_dir():
    global _count
    dir_to_watch = BASE_DIR / f"base{_count}"
    dir_to_watch.mkdir()
    _count += 1
    return {
        "dirToWatch": str(dir_to_watch),
        "file0ToWatch": str(dir_to_watch / "file0.txt"),
        "file1ToWatch": str(dir_to_watch / "file1.txt"),
        "subDirToWatch": str(dir_to_watch / "subdir"),
        "file2ToWatch": str(dir_to_watch / "subdir" / "file2.txt"),
    }


async def _test_watch(files, recursive, change, results):
    flow = [
        {"id": "0", "type": "tab"},
        {"id": "1", "type": "watch", "z": "0", "name": "watch", "files": files, "recursive": recursive,
         "wires": [["2"]]},
        {"id": "2", "type": "test-once", "z": "0"},
    ]
    task = asyncio.ensure_future(pnex_flow.run_flows_for_once(1.5, flow, [], TEST_PNEX_FLOW_CONFIG))
    await asyncio.sleep(0.5)  # upstream: wait for preparation
    change()
    msgs = await task

    processed = set()
    count = 0
    for msg in msgs:
        assert 'file' in msg
        file = msg['file']
        if file in processed:
            continue  # multiple messages come in rare case
        processed.add(file)
        if file == 'subdir':
            continue  # some platforms report the directory of a changed file
        assert file in results
        result = results[file]
        assert msg['payload'] == result['payload']
        assert msg['type'] == result['type']
        if 'size' in result:
            assert msg['size'] == result['size']
        count += 1
    assert count == len(results)


def _append(path, text):
    with open(path, "a", encoding="utf8") as f:
        f.write(text)


@pytest.mark.describe('watch Node')
class TestWatchNode:
    @pytest.mark.asyncio
    @pytest.mark.it('should watch a file to be changed')
    async def test_0001(self):
        files = _prepare_dir()
        Path(files["file0ToWatch"]).write_text("")
        results = {'file0.txt': {'payload': files["file0ToWatch"], 'topic': files["file0ToWatch"],
                                 'type': 'file', 'size': 5}}
        await _test_watch(files["file0ToWatch"], False, lambda: _append(files["file0ToWatch"], "ABCDE"), results)

    @pytest.mark.asyncio
    @pytest.mark.it('should watch multiple files to be changed')
    async def test_0002(self):
        files = _prepare_dir()
        Path(files["file0ToWatch"]).write_text("")
        Path(files["file1ToWatch"]).write_text("")
        results = {
            'file0.txt': {'payload': files["file0ToWatch"], 'topic': files["file0ToWatch"], 'type': 'file'},
            'file1.txt': {'payload': files["file1ToWatch"], 'topic': files["file1ToWatch"], 'type': 'file'},
        }

        def change():
            _append(files["file0ToWatch"], "ABCDE")
            _append(files["file1ToWatch"], "123")

        await _test_watch(files["file0ToWatch"] + "," + files["file1ToWatch"], False, change, results)

    @pytest.mark.asyncio
    @pytest.mark.it('should watch attribute of a file to be changed')
    async def test_0003(self):
        files = _prepare_dir()
        Path(files["file0ToWatch"]).write_text("")
        os.chmod(files["file0ToWatch"], 0o444)
        results = {'file0.txt': {'payload': files["file0ToWatch"], 'topic': files["file0ToWatch"], 'type': 'file'}}
        await _test_watch(files["file0ToWatch"], False, lambda: os.chmod(files["file0ToWatch"], 0o777), results)

    @pytest.mark.asyncio
    @pytest.mark.it('should watch a file in a directory to be changed')
    async def test_0004(self):
        files = _prepare_dir()
        Path(files["file0ToWatch"]).write_text("")
        results = {'file0.txt': {'payload': files["file0ToWatch"], 'topic': files["file0ToWatch"], 'type': 'file'}}
        await _test_watch(files["dirToWatch"], True, lambda: _append(files["file0ToWatch"], "ABCDE"), results)

    @pytest.mark.asyncio
    @pytest.mark.it('should watch a sub directory in a directory to be changed')
    async def test_0005(self):
        files = _prepare_dir()
        os.mkdir(files["subDirToWatch"])
        results = {'file2.txt': {'payload': files["file2ToWatch"], 'type': 'file'}}
        await _test_watch(files["dirToWatch"], True, lambda: _append(files["file2ToWatch"], "ABCDE"), results)
