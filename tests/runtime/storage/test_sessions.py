"""Ported specs for the sessions of the `localfilesystem` storage (`localfilesystem/sessions.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/sessions_spec.js`
(v5.0.12). The tests drive `pnex_flow.LocalFileSystem`, which keeps the sessions in
`<userDir>/.sessions.json`.
"""

import pytest

from tests import *


def _init(user_dir):
    storage = pnex_flow.LocalFileSystem({"userDir": str(user_dir)})
    storage.init()
    return storage


@pytest.mark.describe('storage/localfilesystem/sessions')
class TestSessions:

    @pytest.mark.it('should handle non-existent sessions')
    def test_non_existent(self, user_dir):
        storage = _init(user_dir)
        assert not (user_dir / '.sessions.json').exists()
        assert storage.get_sessions() == {}

    @pytest.mark.it('should handle corrupt sessions')
    def test_corrupt(self, user_dir):
        (user_dir / '.sessions.json').write_text('[This is not json')
        storage = _init(user_dir)
        assert storage.get_sessions() == {}

    @pytest.mark.it('should handle sessions')
    def test_sessions(self, user_dir):
        storage = _init(user_dir)
        sessions = {"abc": {"type": "creds"}}
        storage.save_sessions(sessions)
        assert (user_dir / '.sessions.json').exists()
        assert storage.get_sessions() == sessions
