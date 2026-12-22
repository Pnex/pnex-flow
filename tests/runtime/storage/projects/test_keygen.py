"""Ported specs for `ssh-keygen` (`projects/ssh/keygen.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/projects/
ssh/keygen_spec.js` (v5.0.12). The upstream spec stubs `child_process.spawn`. Here a test double of
`ssh-keygen` records its arguments. The checks of the size and the passphrase run before the
program, so it never runs for them.
"""

import pytest

from tests import *


@pytest.mark.describe('localfilesystem/projects/ssh/keygen')
class TestKeygen:

    @pytest.mark.it('invokes sshkeygen')
    def test_invokes(self, fake_program):
        keygen, calls = fake_program(['result'])
        output = pnex_flow.storage_generate_key(keygen, location='location', comment='comment',
                                                password='password', size=1024)
        assert output == 'result'
        assert calls()[0]['args'] == ['-q', '-t', 'rsa', '-b', '1024', '-f', 'location', '-C', 'comment',
                                      '-N', 'password']

    @pytest.mark.it('reports passphrase too short')
    def test_passphrase_too_short(self, fake_program):
        keygen, calls = fake_program(['result'])
        with pytest.raises(pnex_flow.StorageError) as e:
            pnex_flow.storage_generate_key(keygen, location='location', comment='comment', password='123', size=1024)
        assert e.value.code == 'key_passphrase_too_short'
        assert calls() == []

    @pytest.mark.it('reports key length too short')
    def test_key_length_too_short(self, fake_program):
        keygen, calls = fake_program(['result'])
        with pytest.raises(pnex_flow.StorageError) as e:
            pnex_flow.storage_generate_key(keygen, location='location', comment='comment', password='password',
                                           size=123)
        assert e.value.code == 'key_length_too_short'
        assert calls() == []
