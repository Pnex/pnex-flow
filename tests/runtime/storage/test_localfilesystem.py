"""Ported specs for the `localfilesystem` storage module (`storage/localfilesystem/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/index_spec.js`
(v5.0.12). The tests drive `pnex_flow.LocalFileSystem` (`crates/pymod/src/storage.rs`). The fsync
specs count the `fsync` calls of the storage and make them fail with `storage_fsync`, where
upstream spies on `fs.fsync`.
"""

import json
import os
import socket
import sys

import pytest

from tests import *

TEST_FLOW = [{"type": "tab", "id": "d8be2a6d.2741d8", "label": "Sheet 1"}]


def _init(settings):
    storage = pnex_flow.LocalFileSystem(settings)
    storage.init()
    return storage


def _default_flow_file():
    return 'flows_' + socket.gethostname() + '.json'


@pytest.fixture
def env(monkeypatch):
    for key in ['NODE_RED_HOME', 'HOMEPATH', 'HOME', 'USERPROFILE']:
        monkeypatch.delenv(key, raising=False)
    return monkeypatch


@pytest.mark.describe('storage/localfilesystem')
class TestLocalFileSystem:

    @pytest.mark.it('should initialise the user directory')
    def test_initialise_user_directory(self, user_dir):
        _init({"userDir": str(user_dir)})
        assert (user_dir / 'lib').exists()
        assert (user_dir / 'lib' / 'flows').exists()

    @pytest.mark.it('should set userDir to NRH if .config.json presents')
    def test_user_dir_nrh(self, user_dir, env):
        nrh = user_dir / 'NRH'
        nrh.mkdir()
        (nrh / '.config.json').write_text('{}')
        env.setenv('NODE_RED_HOME', str(nrh))
        storage = _init({})
        assert (nrh / 'lib' / 'flows').exists()
        assert storage.user_dir() == str(nrh)

    @pytest.mark.it('should set userDir to HOMEPATH/.node-red if .config.json presents')
    def test_user_dir_homepath(self, user_dir, env):
        env.setenv('NODE_RED_HOME', str(user_dir / 'NRH'))
        homepath = user_dir / 'HOMEPATH'
        (homepath / '.node-red').mkdir(parents=True)
        (homepath / '.node-red' / '.config.json').write_text('{}')
        env.setenv('HOMEPATH', str(homepath))
        storage = _init({})
        assert (homepath / '.node-red' / 'lib' / 'flows').exists()
        assert storage.user_dir() == str(homepath / '.node-red')

    @pytest.mark.it('should set userDir to HOME/.node-red')
    def test_user_dir_home(self, user_dir, env):
        env.setenv('NODE_RED_HOME', str(user_dir / 'NRH'))
        env.setenv('HOMEPATH', str(user_dir / 'HOMEPATH'))
        home = user_dir / 'HOME'
        home.mkdir()
        env.setenv('HOME', str(home))
        storage = _init({})
        assert (home / '.node-red' / 'lib' / 'flows').exists()
        assert storage.user_dir() == str(home / '.node-red')

    @pytest.mark.it('should set userDir to USERPROFILE/.node-red')
    def test_user_dir_userprofile(self, user_dir, env):
        env.setenv('NODE_RED_HOME', str(user_dir / 'NRH'))
        env.setenv('HOME', '')
        env.setenv('HOMEPATH', str(user_dir / 'HOMEPATH'))
        profile = user_dir / 'USERPROFILE'
        profile.mkdir()
        env.setenv('USERPROFILE', str(profile))
        storage = _init({})
        assert (profile / '.node-red' / 'lib' / 'flows').exists()
        assert storage.user_dir() == str(profile / '.node-red')

    @pytest.mark.it('should handle missing flow file')
    def test_missing_flow_file(self, user_dir):
        storage = _init({"userDir": str(user_dir)})
        assert not (user_dir / _default_flow_file()).exists()
        assert storage.get_flows() == []

    @pytest.mark.it('should handle empty flow file, no backup')
    def test_empty_flow_file_no_backup(self, user_dir):
        storage = _init({"userDir": str(user_dir)})
        (user_dir / _default_flow_file()).write_text('')
        assert storage.get_flows() == []

    @pytest.mark.it('should handle empty flow file, restores backup')
    def test_empty_flow_file_restores_backup(self, user_dir):
        storage = _init({"userDir": str(user_dir)})
        flow_file = _default_flow_file()
        (user_dir / flow_file).write_text('')
        backup = user_dir / ('.' + flow_file + '.backup')
        assert not backup.exists()
        backup.write_text(json.dumps(TEST_FLOW))
        assert storage.get_flows() == TEST_FLOW

    @pytest.mark.it('should save flows to the default file')
    def test_save_flows_default_file(self, user_dir):
        storage = _init({"userDir": str(user_dir)})
        flow_file = user_dir / _default_flow_file()
        backup = user_dir / ('.' + _default_flow_file() + '.backup')
        assert not flow_file.exists()
        storage.save_flows(TEST_FLOW)
        assert flow_file.exists()
        assert not backup.exists()
        assert storage.get_flows() == TEST_FLOW

    @pytest.mark.it('should save flows to the specified file')
    def test_save_flows_specified_file(self, user_dir):
        flow_file = user_dir / 'test.json'
        storage = _init({"userDir": str(user_dir), "flowFile": str(flow_file)})
        storage.save_flows(TEST_FLOW)
        assert not (user_dir / _default_flow_file()).exists()
        assert flow_file.exists()
        assert storage.get_flows() == TEST_FLOW

    @pytest.mark.it('should format the flows file when flowFilePretty specified')
    def test_flow_file_pretty(self, user_dir):
        flow_file = user_dir / 'test.json'
        storage = _init({"userDir": str(user_dir), "flowFile": str(flow_file), "flowFilePretty": True})
        storage.save_flows(TEST_FLOW)
        assert len(flow_file.read_text().split('\n')) > 1
        assert storage.get_flows() == TEST_FLOW

    @pytest.mark.it('should fsync the flows file')
    def test_fsync(self, user_dir):
        flow_file = user_dir / 'test.json'
        storage = _init({"editorTheme": {"projects": {"enabled": False}}, "userDir": str(user_dir),
                         "flowFile": str(flow_file)})
        before = pnex_flow.storage_fsync()
        storage.save_flows(TEST_FLOW)
        assert pnex_flow.storage_fsync() > before

    @pytest.mark.it('should log fsync errors and continue')
    def test_fsync_errors(self, user_dir):
        flow_file = user_dir / 'test.json'
        storage = _init({"userDir": str(user_dir), "flowFile": str(flow_file)})
        before = pnex_flow.storage_fsync(fail=True)
        try:
            storage.save_flows(TEST_FLOW)
        finally:
            after = pnex_flow.storage_fsync(fail=False)
        assert after > before
        assert storage.get_flows() == TEST_FLOW

    @pytest.mark.it('should backup the flows file')
    def test_backup_flows_file(self, user_dir):
        flow_file = user_dir / 'test.json'
        backup = user_dir / '.test.json.backup'
        storage = _init({"userDir": str(user_dir), "flowFile": str(flow_file)})
        storage.save_flows(TEST_FLOW)
        assert not backup.exists()
        content = flow_file.read_text()
        storage.save_flows([{"type": "tab", "id": "bc5672ad.2741d8", "label": "Sheet 2"}])
        assert backup.exists()
        assert backup.read_text() == content
        assert flow_file.read_text() != content
        assert not (user_dir / _default_flow_file()).exists()

    @pytest.mark.it('should handle missing credentials')
    def test_missing_credentials(self, user_dir):
        storage = _init({"userDir": str(user_dir), "flowFile": str(user_dir / 'test.json')})
        assert not (user_dir / 'test_cred.json').exists()
        assert storage.get_credentials() == {}

    @pytest.mark.it('should handle credentials')
    def test_credentials(self, user_dir):
        storage = _init({"userDir": str(user_dir), "flowFile": str(user_dir / 'test.json')})
        credentials = {"abc": {"type": "creds"}}
        storage.save_credentials(credentials)
        assert (user_dir / 'test_cred.json').exists()
        assert storage.get_credentials() == credentials

    @pytest.mark.it('should backup existing credentials')
    def test_backup_credentials(self, user_dir):
        storage = _init({"userDir": str(user_dir), "flowFile": str(user_dir / 'test.json')})
        (user_dir / 'test_cred.json').write_text('{}')
        backup = user_dir / '.test_cred.json.backup'
        assert not backup.exists()
        storage.save_credentials({"abc": {"type": "creds"}})
        assert (user_dir / 'test_cred.json').exists()
        assert backup.exists()

    @pytest.mark.it('should format the creds file when flowFilePretty specified')
    def test_credentials_pretty(self, user_dir):
        storage = _init({"userDir": str(user_dir), "flowFile": str(user_dir / 'test.json'),
                         "flowFilePretty": True})
        credentials = {"abc": {"type": "creds"}}
        storage.save_credentials(credentials)
        assert len((user_dir / 'test_cred.json').read_text().split('\n')) > 1
        assert storage.get_credentials() == credentials

    @pytest.mark.it('should handle flow file in random unc path and non-existent subfolder')
    def test_unc_path(self, user_dir):
        # Upstream only runs this test on Windows (a UNC path). Elsewhere the flows file is in a
        # subfolder that does not exist yet.
        flow_file = user_dir / 'some' / 'random' / 'path'
        if sys.platform == 'win32':
            flow_file = '\\\\localhost\\' + str(flow_file).replace(':', '$', 1)
        storage = _init({"userDir": str(user_dir), "flowFile": str(flow_file)})
        assert not os.path.exists(flow_file)
        storage.save_flows(TEST_FLOW)
        assert os.path.exists(flow_file)
        assert storage.get_flows() == TEST_FLOW
