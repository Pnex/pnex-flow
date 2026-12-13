"""Ported specs for the SSH keys of the users (`projects/ssh/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/projects/
ssh/index_spec.js` (v5.0.10). The tests drive `pnex_flow.SshKeys` with the real `ssh-keygen`.
`HOME` is a directory that does not exist, so no system key shows, as upstream sets it.
"""

import pytest

from tests import *

pytestmark = pytest.mark.timeout(60)

KEY = ("ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAACAQD3a+sgtgzSbbliWxmOq5p6+H/mE+0gjWfLWrkIVmHENd1mifV4uCmIHAR2Nfuad"
       "UYMQ3+bQ90kpmmEKTMYPsyentsKpHQZxTzG7wOCAIpJnbPTHDMxEJhVTaAwEjbVyMSIzTTPfnhoavWIBu0+uMgKDDlBm+RjlgkFlyhXy"
       "CN6UwFrIUUMH6Gw+eQHLiooKIl8ce7uDxIlt+9b7hFCU+sQ3kvuse239DZluu6+8buMWqJvrEHgzS9adRFKku8nSPAEPYn85vDi7OgVA"
       "cLQufknNgs47KHBAx9h04LeSrFJ/P5J1b//ItRpMOIme+O9d1BR46puzhvUaCHLdvO9czj+OmW+dIm+QIk6lZIOOMnppG72kZxtLfeK"
       "T16ur+2FbwAdL9ItBp4BI/YTlBPoa5mLMxpuWfmX1qHntvtGc9wEwS1P7YFfmF3XiK5apxalzrn0Qlr5UmDNbVIqJb1OlbC0w03Z0ok"
       "tti1xT+R2DGOLWM4lBbpXDHV1BhQ7oYOvbUD8Cnof55lTP0WHHsOHlQc/BGDti1XA9aBX/OzVyzBUYEf0pkimsD0RYo6aqt7QwehJYdlz"
       "9x1NBguBffT0s4NhNb9IWr+ASnFPvNl2sw4XH/8U0J0q8ZkMpKkbLM1Zdp1Fv00GF0f5UNRokai6uM3w/ccantJ3WvZ6GtctqytWrw== \n")


@pytest.fixture
def ssh(user_dir, monkeypatch):
    monkeypatch.setenv('HOME', '/tmp/doesnt/exist')
    for key in ['USERPROFILE', 'HOMEPATH']:
        monkeypatch.delenv(key, raising=False)
    return pnex_flow.SshKeys(str(user_dir))


@pytest.fixture
def key_dir(user_dir):
    return user_dir / 'projects' / '.sshkeys'


def _keys(key_dir, user, names, public=True, private=True):
    for name in names:
        if private:
            (key_dir / f'{user}_{name}').write_text('')
        if public:
            (key_dir / f'{user}_{name}.pub').write_text('')


def _names(ssh, user='test'):
    return [k['name'] for k in ssh.list_ssh_keys(user)]


def _generated(ssh, key_dir, options):
    assert ssh.generate_ssh_key('test', options) == options['name']
    assert (key_dir / f'test_{options["name"]}').exists()
    assert (key_dir / f'test_{options["name"]}.pub').exists()


def _code(ssh, options):
    with pytest.raises(pnex_flow.StorageError) as e:
        ssh.generate_ssh_key('test', options)
    return e.value.code


@pytest.mark.describe('storage/localfilesystem/projects/ssh')
class TestSsh:

    @pytest.mark.it('should create sshkey directory when sshkey initializes')
    def test_init(self, ssh, key_dir):
        assert key_dir.is_dir()

    @pytest.mark.it('should get sshkey empty list if there is no sshkey file')
    def test_empty(self, ssh):
        assert ssh.list_ssh_keys('test') == []

    @pytest.mark.it('should get sshkey list')
    def test_list(self, ssh, key_dir):
        _keys(key_dir, 'test', ['test-key01', 'test-key02'])
        assert sorted(_names(ssh)) == ['test-key01', 'test-key02']

    @pytest.mark.it('should not get sshkey file if there is only private key')
    def test_only_private(self, ssh, key_dir):
        _keys(key_dir, 'test', ['test-key01', 'test-key02'])
        _keys(key_dir, 'test', ['test-key03', 'test-key04'], public=False)
        assert sorted(_names(ssh)) == ['test-key01', 'test-key02']

    @pytest.mark.it('should not get sshkey file if there is only public key')
    def test_only_public(self, ssh, key_dir):
        _keys(key_dir, 'test', ['test-key01', 'test-key02'])
        for name in ['test-key03', '.test-key04']:
            (key_dir / name).mkdir()
        assert sorted(_names(ssh)) == ['test-key01', 'test-key02']

    @pytest.mark.it('should get sshkey list that does not have directory')
    def test_no_directory(self, ssh, key_dir):
        _keys(key_dir, 'test', ['test-key01', 'test-key02'])
        _keys(key_dir, 'other', ['test-key03', 'test-key04'])
        assert sorted(_names(ssh)) == ['test-key01', 'test-key02']

    @pytest.mark.it('should get sshkey list that have keys of specified user')
    def test_specified_user(self, ssh, key_dir):
        _keys(key_dir, 'test', ['test-key01', 'test-key02'])
        _keys(key_dir, 'other', ['test-key03', 'test-key04'])
        assert sorted(_names(ssh)) == ['test-key01', 'test-key02']
        assert sorted(_names(ssh, 'other')) == ['test-key03', 'test-key04']

    @pytest.mark.it('should generate sshkey file with empty data')
    def test_generate_empty(self, ssh, key_dir):
        _generated(ssh, key_dir, {"name": "test-key01"})

    @pytest.mark.it('should generate sshkey file with only comment data')
    def test_generate_comment(self, ssh, key_dir):
        _generated(ssh, key_dir, {"comment": "test@test.com", "name": "test-key01"})

    @pytest.mark.it('should generate sshkey file with password data')
    def test_generate_password(self, ssh, key_dir):
        _generated(ssh, key_dir, {"comment": "test@test.com", "name": "test-key01", "password": "testtest"})

    @pytest.mark.it('should generate sshkey file with size data')
    def test_generate_size(self, ssh, key_dir):
        _generated(ssh, key_dir, {"comment": "test@test.com", "name": "test-key01", "size": 4096})

    @pytest.mark.it('should generate sshkey file with password & size data')
    def test_generate_password_size(self, ssh, key_dir):
        _generated(ssh, key_dir, {"comment": "test@test.com", "name": "test-key01", "password": "testtest",
                                  "size": 4096})

    @pytest.mark.it('should reject an sshkey with an invalid name')
    def test_invalid_name(self, ssh):
        with pytest.raises(pnex_flow.StorageError) as e:
            ssh.generate_ssh_key('test', {"name": "test key"})
        assert e.value.message == 'Invalid SSH Key name'
        assert e.value.code == 'invalid_key_name'

    @pytest.mark.it('should not generate sshkey file with illegal size data')
    def test_illegal_size(self, ssh):
        assert _code(ssh, {"comment": "test@test.com", "name": "test-key01", "size": 1023}) == 'key_length_too_short'

    @pytest.mark.it('should not generate sshkey file with illegal password')
    def test_illegal_password(self, ssh):
        code = _code(ssh, {"comment": "test@test.com", "name": "test-key01", "password": "aa"})
        assert code == 'key_passphrase_too_short'

    @pytest.mark.it('should get sshkey file content')
    def test_content(self, ssh, key_dir):
        (key_dir / 'test_test-key01').write_text('')
        (key_dir / 'test_test-key01.pub').write_text(KEY)
        assert ssh.get_ssh_key('test', 'test-key01') == KEY

    @pytest.mark.it('should delete sshkey files')
    def test_delete(self, ssh, key_dir):
        _keys(key_dir, 'test', ['test-key01'])
        ssh.delete_ssh_key('test', 'test-key01')
        assert not (key_dir / 'test_test-key01').exists()
        assert not (key_dir / 'test_test-key01.pub').exists()
