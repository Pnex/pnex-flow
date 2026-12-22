"""Ported specs for the storage (`storage/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/index_spec.js` (v5.0.12).
The tests drive `pnex_flow.Storage` (`crates/pymod/src/storage.rs`). A storage module that is not
a name is an object with the functions of the module interface: here a Python object, as an
embedding Rust program gives a `StorageModule`. In the settings file, `storageModule` can only
name the built-in `localfilesystem` module (a module object needs Node.js).
"""

import os

import pytest

from tests import *


class Recorder:
    """A storage module that records its calls."""

    def __init__(self):
        self.calls = []

    def init(self, settings):
        assert isinstance(settings, dict)
        self.calls.append('init')

    def get_flows(self):
        self.calls.append('get_flows')
        return []

    def save_flows(self, flows, user):
        assert flows == []
        self.calls.append('save_flows')

    def get_credentials(self):
        self.calls.append('get_credentials')
        return {}

    def save_credentials(self, credentials):
        self.calls.append(('save_credentials', credentials))

    def get_settings(self):
        self.calls.append('get_settings')

    def save_settings(self, settings):
        self.calls.append(('save_settings', settings))

    def get_sessions(self):
        self.calls.append('get_sessions')

    def save_sessions(self, sessions):
        self.calls.append(('save_sessions', sessions))

    def get_all_flows(self):
        self.calls.append('get_all_flows')
        return {}

    def get_flow(self, name):
        self.calls.append(('get_flow', name))
        return ''

    def save_flow(self, name, data):
        self.calls.append(('save_flow', name, data))

    def get_library_entry(self, kind, path):
        self.calls.append(('get_library_entry', kind, path))
        return []

    def save_library_entry(self, kind, path, meta, body):
        self.calls.append(('save_library_entry', kind, path, meta, body))


class FlowLibrary:
    """A module with only the library functions (`respects deprecated flow library functions`)."""

    def __init__(self):
        self.saved = None

    def init(self, settings):
        pass

    def get_library_entry(self, kind, path):
        if kind == 'flows':
            if path in ('/', '\\'):
                return ['a', {"fn": "test.json"}]
            if path in ('/a', '\\a'):
                return [{"fn": "test2.json"}]
            if path == os.path.join('a', 'test2.json'):
                return 'test content'
        return None

    def save_library_entry(self, kind, path, meta, body):
        self.saved = (kind, path, meta, body)


class InitOnly:
    def init(self, settings):
        pass


@pytest.mark.describe('red/storage/index')
class TestStorageIndex:

    @pytest.mark.it('rejects the promise when settings suggest loading a bad module')
    def test_bad_module(self):
        with pytest.raises(pnex_flow.StorageError) as e:
            pnex_flow.Storage.select({"storageModule": "thisaintloading"}, "thisaintloading")
        assert e.value.code == 'MODULE_NOT_FOUND'

    @pytest.mark.it('non-string storage module')
    def test_non_string_module(self):
        module = Recorder()
        pnex_flow.Storage(module)
        assert module.calls == ['init']

    @pytest.mark.it('respects storage interface')
    def test_interface(self):
        module = Recorder()
        storage = pnex_flow.Storage(module)
        storage.get_flows()
        storage.save_flows({"flows": [], "credentials": {}})
        storage.get_settings()
        storage.save_settings(True)
        storage.get_sessions()
        storage.save_sessions(True)
        storage.get_all_flows()
        storage.get_flow('name')
        storage.save_flow('name', 'data')
        storage.get_library_entry('type', 'name')
        storage.save_library_entry('type', 'name', {"meta": True}, 'body')
        assert module.calls == [
            'init', 'get_flows', 'get_credentials', 'save_flows', 'get_settings', ('save_settings', True),
            'get_sessions', ('save_sessions', True), 'get_all_flows', ('get_flow', 'name'),
            ('save_flow', 'name', 'data'), ('get_library_entry', 'type', 'name'),
            ('save_library_entry', 'type', 'name', {"meta": True}, 'body')]

    @pytest.mark.describe('respects deprecated flow library functions')
    class TestDeprecatedFlowLibrary:

        @pytest.mark.it('getAllFlows')
        def test_get_all_flows(self):
            storage = pnex_flow.Storage(FlowLibrary())
            assert storage.get_all_flows() == {"d": {"a": {"f": ['test2']}}, "f": ['test']}

        @pytest.mark.it('getFlow')
        def test_get_flow(self):
            storage = pnex_flow.Storage(FlowLibrary())
            assert storage.get_flow(os.path.join('a', 'test2.json')) == 'test content'

        @pytest.mark.it('saveFlow')
        def test_save_flow(self):
            module = FlowLibrary()
            storage = pnex_flow.Storage(module)
            storage.save_flow(os.path.join('a', 'test2.json'), 'new content')
            assert module.saved == ('flows', os.path.join('a', 'test2.json'), {}, 'new content')

    @pytest.mark.describe('handles missing settings/sessions interface')
    class TestMissingInterface:

        @pytest.mark.it('defaults missing getSettings')
        def test_get_settings(self):
            assert pnex_flow.Storage(InitOnly()).get_settings() is None

        @pytest.mark.it('defaults missing saveSettings')
        def test_save_settings(self):
            pnex_flow.Storage(InitOnly()).save_settings({})

        @pytest.mark.it('defaults missing getSessions')
        def test_get_sessions(self):
            assert pnex_flow.Storage(InitOnly()).get_sessions() is None

        @pytest.mark.it('defaults missing saveSessions')
        def test_save_sessions(self):
            pnex_flow.Storage(InitOnly()).save_sessions({})
