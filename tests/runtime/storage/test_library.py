"""Ported specs for the library of the `localfilesystem` storage (`localfilesystem/library.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/library_spec.js`
(v5.0.10). The tests drive `pnex_flow.LocalFileSystem`, which keeps the entries in
`<userDir>/lib/<type>`.
"""

import os

import pytest

from tests import *


def _init(user_dir):
    storage = pnex_flow.LocalFileSystem({"userDir": str(user_dir)})
    storage.init()
    return storage


def _create_object_library(user_dir, kind='object'):
    lib = user_dir / 'lib' / kind
    lib.mkdir(exist_ok=True)
    for d in ['A', 'B', 'B/C', 'D']:
        (lib / d).mkdir()
    if kind in ('functions', 'object'):
        (lib / 'file1.js').write_text('// abc: def\n// not a metaline \n\n Hi', encoding='utf-8')
        (lib / 'B' / 'file2.js').write_text('// ghi: jkl\n// not a metaline \n\n Hi', encoding='utf-8')
        (lib / 'D' / 'file3.js').write_text('// mno: 日本語テスト\n\nこんにちわ', encoding='utf-8')
    if kind in ('flows', 'object'):
        (lib / 'B' / 'flow.json').write_text('Hi', encoding='utf-8')


@pytest.mark.describe('storage/localfilesystem/library')
class TestLibrary:

    @pytest.mark.it('should return an empty list of library objects')
    def test_empty(self, user_dir):
        assert _init(user_dir).get_library_entry('object', '') == []

    @pytest.mark.it('should return an empty list of library objects (path=/)')
    def test_empty_root(self, user_dir):
        assert _init(user_dir).get_library_entry('object', '/') == []

    @pytest.mark.it('should return an error for a non-existent library object')
    def test_non_existent(self, user_dir):
        with pytest.raises(pnex_flow.StorageError):
            _init(user_dir).get_library_entry('object', 'A/B')

    @pytest.mark.it('should return a directory listing of library objects')
    def test_listing(self, user_dir):
        storage = _init(user_dir)
        _create_object_library(user_dir)
        assert storage.get_library_entry('object', '') == ['A', 'B', 'D', {"abc": "def", "fn": "file1.js"}]
        assert storage.get_library_entry('object', 'B') == ['C', {"ghi": "jkl", "fn": "file2.js"}, {"fn": "flow.json"}]
        assert storage.get_library_entry('object', 'B/C') == []
        assert storage.get_library_entry('object', 'D') == [{"mno": "日本語テスト", "fn": "file3.js"}]

    @pytest.mark.it('should load a flow library object with .json unspecified')
    def test_flow_without_json(self, user_dir):
        storage = _init(user_dir)
        _create_object_library(user_dir, 'flows')
        assert storage.get_library_entry('flows', 'B/flow') == 'Hi'

    @pytest.mark.it('should return a library object')
    def test_object(self, user_dir):
        storage = _init(user_dir)
        _create_object_library(user_dir)
        assert storage.get_library_entry('object', 'B/file2.js') == '// not a metaline \n\n Hi'

    @pytest.mark.it('should return a newly saved library function')
    def test_saved_function(self, user_dir):
        storage = _init(user_dir)
        _create_object_library(user_dir, 'functions')
        assert storage.get_library_entry('functions', 'B') == ['C', {"ghi": "jkl", "fn": "file2.js"}]
        ft = os.path.join('B', 'D', 'file3.js')
        storage.save_library_entry('functions', ft, {"mno": "pqr"}, '// another non meta line\n\n Hi There')
        assert storage.get_library_entry('functions', os.path.join('B', 'D')) == [{"mno": "pqr", "fn": "file3.js"}]
        assert storage.get_library_entry('functions', ft) == '// another non meta line\n\n Hi There'

    @pytest.mark.it('should finish writing a library entry before the save resolves')
    def test_finish_writing(self, user_dir):
        storage = _init(user_dir)
        storage.save_library_entry('functions', 'file4.js', {"mno": "pqr"}, 'Hi')
        path = user_dir / 'lib' / 'functions' / 'file4.js'
        assert path.exists()
        assert not (user_dir / 'lib' / 'functions' / 'file4.js.$$$').exists()

    @pytest.mark.it('should return a newly saved library flow')
    def test_saved_flow(self, user_dir):
        storage = _init(user_dir)
        _create_object_library(user_dir, 'flows')
        assert storage.get_library_entry('flows', 'B') == ['C', {"fn": "flow.json"}]
        ft = os.path.join('B', 'D', 'file3')
        storage.save_library_entry('flows', ft, {"mno": "pqr"}, 'Hi')
        assert storage.get_library_entry('flows', os.path.join('B', 'D')) == [{"mno": "pqr", "fn": "file3.json"}]
        assert storage.get_library_entry('flows', ft + '.json') == 'Hi'

    @pytest.mark.it('should return a newly saved library flow (multi-byte character)')
    def test_saved_flow_multibyte(self, user_dir):
        storage = _init(user_dir)
        _create_object_library(user_dir, 'flows')
        ft = os.path.join('B', 'D', 'file4')
        storage.save_library_entry('flows', ft, {"mno": "pqr"}, 'こんにちわこんにちわこんにちわ')
        assert storage.get_library_entry('flows', os.path.join('B', 'D')) == [{"mno": "pqr", "fn": "file4.json"}]
        assert storage.get_library_entry('flows', ft + '.json') == 'こんにちわこんにちわこんにちわ'
