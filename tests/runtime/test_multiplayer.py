"""Spec of the sessions that editors share (`runtime/lib/multiplayer/index.js`), skipped.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/multiplayer/index_spec.js` (v5.0.12).
"""

import pytest

from tests.editor_api import RedServer

MULTIPLAYER = ("`editorTheme.multiplayer` shows the other users of the editor, and their pointers: PNeX Flow keeps no "
               "state for each editor on the device, so the server refuses the setting at start (NotSupported)")


@pytest.mark.timeout(60)
def test_the_setting_is_refused(tmp_path):
    with pytest.raises(RuntimeError, match='multiplayer'):
        RedServer(tmp_path, settings={"editorTheme": {"multiplayer": {"enabled": True}}}).start()


@pytest.mark.describe('multiplayer')
class TestMultiplayer:

    @pytest.mark.skip(reason=MULTIPLAYER)
    @pytest.mark.it('lists an active session to a new connection')
    def test_session_1(self):
        pass

    @pytest.mark.skip(reason=MULTIPLAYER)
    @pytest.mark.it('marks a session inactive when its connection is removed')
    def test_session_2(self):
        pass

    @pytest.mark.skip(reason=MULTIPLAYER)
    @pytest.mark.it('does not leave phantom sessions when one connection sends multiple session ids')
    def test_session_3(self):
        pass

    @pytest.mark.skip(reason=MULTIPLAYER)
    @pytest.mark.it('removes the previous session when a connection switches to another existing session')
    def test_session_4(self):
        pass

    @pytest.mark.skip(reason=MULTIPLAYER)
    @pytest.mark.it('keeps the session when a connection reconnects with the same session id')
    def test_session_5(self):
        pass

    @pytest.mark.skip(reason=MULTIPLAYER)
    @pytest.mark.it('ignores an invalid session id without removing the existing session')
    def test_session_6(self):
        pass

    @pytest.mark.skip(reason=MULTIPLAYER)
    @pytest.mark.it('does not modify a shared anonymous user object')
    def test_session_7(self):
        pass
