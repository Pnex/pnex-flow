"""Ported specs for the credentials of the git remotes (`projects/git/authCache.js`,
`authServer.js` and `authWriter.js`).

Upstreams: `3rd-party/node-red/test/unit/@node-red/runtime/lib/storage/localfilesystem/projects/
git/authCache_spec.js`, `authServer_spec.js` and `authWriter_spec.js` (v5.0.12).

The response server listens on a Unix socket in a private directory. The askpass program of git
is the `pnex-flow` binary itself: with `PNEX_FLOW_GIT_SOCK_PATH` set, it sends the first word of
its arguments to the socket and prints the answer (upstream runs `authWriter.js` with Node.js).
"""

import os
import socket
import subprocess
import sys
import threading

import pytest

from tests import *
from tests.editor_api import _binary

unix_only = pytest.mark.skipif(sys.platform == 'win32', reason=(
    'git remote authentication answers the askpass prompts through a Unix socket; Windows has no '
    'Unix socket support in the PNeX Flow runtime, so authenticated remotes are not supported there'))


def _prompt(path, prompt):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.connect(path)
        s.sendall((prompt + '\n').encode())
        data = b''
        while chunk := s.recv(1024):
            data += chunk
    return data.decode()


@pytest.mark.describe('localfilesystem/projects/git/authCache')
class TestAuthCache:

    @pytest.mark.it('sets/clears auth details for a given project/remote/user')
    def test_user(self):
        cache = pnex_flow.AuthCache()
        assert cache.get('project', 'remote1', 'user1') is None
        assert cache.get('project', 'remote1', 'user2') is None
        cache.set('project', 'remote1', 'user1', {"username": "bar1"})
        cache.set('project', 'remote1', 'user2', {"username": "bar2"})
        assert cache.get('project', 'remote1', 'user1')['username'] == 'bar1'
        assert cache.get('project', 'remote1', 'user2')['username'] == 'bar2'
        cache.clear('project', 'remote1', 'user1')
        assert cache.get('project', 'remote1', 'user1') is None
        assert cache.get('project', 'remote1', 'user2') is not None

    @pytest.mark.it('clears auth details for all users on a given project/remote')
    def test_remote(self):
        cache = pnex_flow.AuthCache()
        cache.set('project', 'remote1', 'user1', {"username": "bar1"})
        cache.set('project', 'remote1', 'user2', {"username": "bar2"})
        cache.set('project', 'remote2', 'user1', {"username": "bar3"})
        cache.clear('project', 'remote1')
        assert cache.get('project', 'remote1', 'user1') is None
        assert cache.get('project', 'remote1', 'user2') is None
        assert cache.get('project', 'remote2', 'user1') is not None

    @pytest.mark.it('clears auth details for all remotes/users on a given project')
    def test_project(self):
        cache = pnex_flow.AuthCache()
        cache.set('project1', 'remote1', 'user1', {"username": "bar1"})
        cache.set('project1', 'remote1', 'user2', {"username": "bar2"})
        cache.set('project2', 'remote2', 'user1', {"username": "bar3"})
        cache.clear('project2')
        assert cache.get('project1', 'remote1', 'user1') is not None
        assert cache.get('project1', 'remote1', 'user2') is not None
        assert cache.get('project2', 'remote2', 'user1') is None


    @pytest.mark.it('does not modify Object.prototype with unsafe keys')
    def test_unsafe_keys(self):
        cache = pnex_flow.AuthCache()
        cache.set('project', '__proto__', 'user1', {"password": "secret1"})
        cache.set('__proto__', 'remote1', 'user1', {"password": "secret2"})
        cache.set('project', 'remote1', '__proto__', {"password": "secret3"})
        assert cache.get('project', '__proto__', 'user1')['password'] == 'secret1'
        assert cache.get('__proto__', 'remote1', 'user1')['password'] == 'secret2'
        assert cache.get('project', 'remote1', '__proto__')['password'] == 'secret3'
        assert cache.get('project', 'constructor', 'user1') is None
        cache.clear('project', '__proto__')
        assert cache.get('project', '__proto__', 'user1') is None

@unix_only
@pytest.mark.describe('localfilesystem/projects/git/authServer')
class TestAuthServer:

    @pytest.mark.it('listens for user/pass prompts and returns provided auth')
    def test_user_pass(self):
        server = pnex_flow.ResponseServer({"username": "TEST_USER", "password": "TEST_PASS"})
        try:
            assert _prompt(server.path(), 'Username') == 'TEST_USER'
            assert _prompt(server.path(), 'Password') == 'TEST_PASS'
        finally:
            server.close()
        assert not os.path.exists(server.path() or '')

    @pytest.mark.it('listens for ssh prompts and returns provided auth')
    def test_ssh(self):
        server = pnex_flow.ResponseServer({"passphrase": "TEST_PASSPHRASE"})
        try:
            assert _prompt(server.path(), 'The') == 'yes'
            assert _prompt(server.path(), 'Enter') == 'TEST_PASSPHRASE'
        finally:
            server.close()


@unix_only
@pytest.mark.describe('localfilesystem/projects/git/authWriter')
class TestAuthWriter:

    @pytest.mark.it('connects to port and sends passphrase')
    def test_sends(self, tmp_path):
        listen_path = str(tmp_path / 'askpass-sock')
        received = []
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
            server.bind(listen_path)
            server.listen(1)

            def serve():
                connection, _ = server.accept()
                with connection:
                    data = b''
                    while b'\n' not in data:
                        data += connection.recv(1024)
                    received.append(data.decode())
                    connection.sendall(b'ANSWER')

            thread = threading.Thread(target=serve)
            thread.start()
            env = {**os.environ, 'PNEX_FLOW_GIT_SOCK_PATH': listen_path}
            result = subprocess.run([str(_binary()), 'TEST_PHRASE_FOO'], env=env, capture_output=True, text=True,
                                    timeout=10)
            thread.join(5)
        assert result.returncode == 0
        assert received == ['TEST_PHRASE_FOO\n']
        assert result.stdout.strip() == 'ANSWER'
