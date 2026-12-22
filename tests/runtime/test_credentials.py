"""Ported specs for the node credentials store.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/nodes/credentials_spec.js` (v5.0.12).
The tests drive `pnex_flow.Credentials` (`crates/pymod/src/credentials.rs`), which wraps the
`Credentials` store of the runtime. The settings stub is a Python object with `get`, `set` and
`delete`: an exception means "settings not available", `None` means "not set". A rejected load
raises `RuntimeError` with the upstream error code. `extract` and `clean` return the nodes as they
leave them, because the bridge cannot change a Python dict in place. `log.warn` calls are
read with `take_warnings()`.
"""

import pytest

from tests import *


class DictSettings:
    def __init__(self, values=None):
        self.values = dict(values or {})

    def get(self, key):
        return self.values.get(key)

    def set(self, key, value):
        self.values[key] = value

    def delete(self, key):
        self.values.pop(key, None)


class DisabledSettings:
    """Upstream `encryptionDisabledSettings`: every key is `false`."""

    def get(self, key):
        return False

    def set(self, key, value):
        pass

    def delete(self, key):
        pass


class UnavailableSettings:
    def __init__(self, credential_secret=None):
        self.credential_secret = credential_secret

    def get(self, key):
        if key == 'credentialSecret' and self.credential_secret:
            return self.credential_secret
        raise RuntimeError()

    def set(self, key, value):
        raise RuntimeError()

    def delete(self, key):
        raise RuntimeError()


def _store(settings=None):
    return pnex_flow.Credentials(settings or DisabledSettings())


# {"node":{user1:"abc",password1:"123"}} encrypted with KEY
KEY = "e3a36f47f005bf2aaa51ce3fc6fcaafd79da8d03f2b1a9281f8fb0a285e6255a"
CRYPTED = {"$": "5b89d8209b5158a3c313675561b1a5b5phN1gDBe81Zv98KqS/hVDmc9EKvaKqRIvcyXYvBlFNzzzJtvN7qfw06i"}


@pytest.mark.describe('red/runtime/nodes/credentials')
class TestCredentials:
    @pytest.mark.it('loads provided credentials')
    def test_0001(self):
        c = _store()
        c.load({"a": {"b": 1, "c": 2}})
        assert c.get("a")["b"] == 1
        assert c.get("a")["c"] == 2

    @pytest.mark.it('adds a new credential')
    def test_0002(self):
        c = _store()
        c.load({"a": {"b": 1, "c": 2}})
        assert c.dirty() is False
        assert c.get("b") is None
        c.add("b", {"foo": "bar"})
        assert c.get("b")["foo"] == "bar"
        assert c.dirty() is True

    @pytest.mark.it('deletes an existing credential')
    def test_0003(self):
        c = _store()
        c.load({"a": {"b": 1, "c": 2}})
        assert c.dirty() is False
        c.delete("a")
        assert c.get("a") is None
        assert c.dirty() is True

    @pytest.mark.it('exports the credentials, clearing dirty flag')
    def test_0004(self):
        c = _store()
        creds = {"a": {"b": 1, "c": 2}}
        c.load(creds)
        c.add("b", {"foo": "bar"})
        assert c.dirty() is True
        exported = c.export()
        # Upstream compares with `creds`, which `add` changed in place (the cache is that object).
        assert exported == {"a": {"b": 1, "c": 2}, "b": {"foo": "bar"}}
        assert c.dirty() is False

    @pytest.mark.it('extract ignores credentials for nodes with unsafe ids')
    def test_extract_ignores_unsafe_ids(self):
        c = _store()
        c.load({})
        c.take_warnings()
        for name in ("__proto__", "constructor", "prototype"):
            node = c.extract({"id": name, "type": "unknown-type", "credentials": {"pollutedCred": {"user": "admin"}}})
            assert "credentials" not in node
            assert c.get(name) is None
        assert len(c.take_warnings()) == 3
        assert c.dirty() is False

    @pytest.mark.it('extract ignores unsafe credential names')
    def test_extract_ignores_unsafe_names(self):
        c = _store()
        c.load({})
        c.extract({"id": "n1", "type": "subflow",
                   "credentials": {"__proto__": {"polluted": "bad"}, "constructor": "bad", "user": "abc"}})
        assert c.get("n1") == {"user": "abc"}

    @pytest.mark.it('add ignores credentials for nodes with unsafe ids')
    def test_add_ignores_unsafe_ids(self):
        c = _store()
        c.load({})
        c.add("__proto__", {"other": {"password": "abc"}})
        assert c.get("__proto__") is None
        assert c.dirty() is False

    @pytest.mark.describe('#clean')
    class TestClean:
        @pytest.mark.it('removes credentials of unknown nodes')
        def test_0001(self):
            c = _store()
            c.load({"a": {"b": 1, "c": 2}, "b": {"d": 3}})
            assert c.dirty() is False
            assert c.get("a") is not None
            assert c.get("b") is not None
            c.clean([{"id": "b"}])
            assert c.dirty() is True
            assert c.get("a") is None
            assert c.get("b") is not None

        @pytest.mark.it('extracts credentials of known nodes')
        def test_0002(self):
            c = _store()
            c.register("testNode", {"b": "text", "c": "password"})
            c.load({"a": {"b": 1, "c": 2}})
            assert c.dirty() is False
            config = c.clean([{"id": "a", "type": "testNode", "credentials": {"b": "newBValue", "c": "newCValue"}}])
            assert c.dirty() is True
            assert c.get("a")["b"] == "newBValue"
            assert c.get("a")["c"] == "newCValue"
            assert "credentials" not in config[0]

    @pytest.mark.it('warns if a node has no credential definition')
    def test_0005(self):
        c = _store()
        c.load({})
        c.take_warnings()
        node = c.extract({"id": "node", "type": "test",
                          "credentials": {"user1": "newUser", "password1": "newPassword"}})
        assert c.take_warnings() != []
        assert "credentials" not in node

    @pytest.mark.it('extract credential updates in the provided node')
    def test_0006(self):
        c = _store()
        definition = {
            "user1": {"type": "text"}, "password1": {"type": "password"},
            "user2": {"type": "text"}, "password2": {"type": "password"},
            "user3": {"type": "text"}, "password3": {"type": "password"},
        }
        c.register("test", definition)
        assert c.get_definition("test") == definition
        c.load({"node": {"user1": "abc", "password1": "123", "user2": "def", "password2": "456",
                         "user3": "ghi", "password3": "789"}})
        node = {"id": "node", "type": "test", "credentials": {
            "password1": "__PWRD__", "user2": "", "password2": "   ",
            "user3": "newUser", "password3": "newPassword"}}
        assert c.dirty() is False
        node = c.extract(node)
        assert "credentials" not in node
        assert c.dirty() is True
        new_creds = c.get("node")
        assert new_creds["user1"] == "abc"
        assert new_creds["password1"] == "123"
        assert "user2" not in new_creds
        assert "password2" not in new_creds
        assert new_creds["user3"] == "newUser"
        assert new_creds["password3"] == "newPassword"

    @pytest.mark.it('extract ignores node without credentials')
    def test_0007(self):
        c = _store()
        c.load({"node": {"user1": "abc", "password1": "123"}})
        assert c.dirty() is False
        c.extract({"id": "node", "type": "test"})
        assert c.dirty() is False

    @pytest.mark.describe('encryption')
    class TestEncryption:
        @pytest.mark.it('migrates to encrypted and generates default key')
        def test_0001(self):
            settings = DictSettings()
            c = _store(settings)
            c.load({"node": {"user1": "abc", "password1": "123"}})
            assert len(settings.values["_credentialSecret"]) == 64
            assert c.dirty() is True
            result = c.export()
            assert "$" in result
            c = _store(settings)
            c.load(result)
            assert c.get("node") is not None

        @pytest.mark.it('uses default key')
        def test_0002(self):
            settings = DictSettings({"_credentialSecret": KEY})
            c = _store(settings)
            c.load(CRYPTED)
            assert c.get("node") is not None
            assert c.dirty() is False
            c.add("node", {"user1": "def", "password1": "456"})
            result = c.export()
            assert "$" in result
            c = _store(settings)
            c.load(result)
            assert c.get("node") == {"user1": "def", "password1": "456"}

        @pytest.mark.it('uses user key')
        def test_0003(self):
            settings = DictSettings({"credentialSecret": KEY})
            c = _store(settings)
            c.load(CRYPTED)
            assert c.dirty() is False
            assert c.get("node") is not None
            c.add("node", {"user1": "def", "password1": "456"})
            result = c.export()
            assert "$" in result
            c = _store(settings)
            c.load(result)
            assert c.get("node") == {"user1": "def", "password1": "456"}

        @pytest.mark.it('uses user key - when settings are otherwise unavailable')
        def test_0004(self):
            settings = UnavailableSettings(KEY)
            c = _store(settings)
            c.load(CRYPTED)
            assert c.get("node") is not None
            c.add("node", {"user1": "def", "password1": "456"})
            result = c.export()
            assert "$" in result
            c = _store(settings)
            c.load(result)
            assert c.get("node") == {"user1": "def", "password1": "456"}

        @pytest.mark.it('migrates from default key to user key')
        def test_0005(self):
            settings = DictSettings({"_credentialSecret": KEY,
                                     "credentialSecret": "aaaaaaaaaaaaaaaaabbbbbbbbbbbbbbbbbcccccccccccccddddddddddddeeeee"})
            c = _store(settings)
            c.load(CRYPTED)
            assert c.dirty() is True
            assert c.get("node") is not None
            result = c.export()
            assert "$" in result
            assert "_credentialSecret" not in settings.values
            c = _store(settings)
            c.load(result)
            assert c.get("node") == {"user1": "abc", "password1": "123"}

        @pytest.mark.it('migrates from default key to user key - unencrypted original')
        def test_0006(self):
            settings = DictSettings({"_credentialSecret": KEY,
                                     "credentialSecret": "aaaaaaaaaaaaaaaaabbbbbbbbbbbbbbbbbcccccccccccccddddddddddddeeeee"})
            c = _store(settings)
            c.load({"node": {"user1": "abc", "password1": "123"}})
            assert c.dirty() is True
            assert c.get("node") is not None
            result = c.export()
            assert "$" in result
            assert "_credentialSecret" not in settings.values
            c = _store(settings)
            c.load(result)
            assert c.get("node") == {"user1": "abc", "password1": "123"}

        @pytest.mark.it('migrates from default key to unencrypted')
        def test_0007(self):
            settings = DictSettings({"_credentialSecret": KEY, "credentialSecret": False})
            c = _store(settings)
            c.load(CRYPTED)
            assert c.dirty() is True
            assert c.get("node") is not None
            result = c.export()
            assert "$" not in result
            assert "_credentialSecret" not in settings.values
            assert result == {"node": {"user1": "abc", "password1": "123"}}

        @pytest.mark.it('handles bad default key - resets credentials')
        def test_0008(self):
            c = _store(DictSettings({"_credentialSecret": "badbad" * 10 + "badb"}))
            with pytest.raises(RuntimeError, match='credentials_load_failed'):
                c.load(CRYPTED)

        @pytest.mark.it('handles bad user key - resets credentials')
        def test_0009(self):
            c = _store(DictSettings({"credentialSecret": "badbad" * 10 + "badb"}))
            with pytest.raises(RuntimeError, match='credentials_load_failed'):
                c.load(CRYPTED)

        @pytest.mark.it('handles bad credentials object - resets credentials')
        def test_0010(self):
            # Upstream accepts a resolve or a `credentials_load_failed` rejection.
            c = _store(DictSettings({"credentialSecret": KEY}))
            try:
                c.load({"BADKEY": CRYPTED["$"]})
            except RuntimeError as err:
                assert 'credentials_load_failed' in str(err)

        @pytest.mark.it('handles unavailable settings - leaves creds unencrypted')
        def test_0011(self):
            c = _store(UnavailableSettings())
            c.load({"node": {"user1": "abc", "password1": "123"}})
            assert c.dirty() is False
            assert c.get("node") is not None
            result = c.export()
            assert "$" not in result
            assert "node" in result

        @staticmethod
        def _export_unchanged(settings, initial):
            creds = {"user1": "def", "password1": "456"}
            c = _store(settings)
            c.load(initial)
            c.add("node", creds)
            first = c.export()
            # A deploy of the same flows adds the same credentials again.
            c.add("node", creds)
            assert c.dirty() is False
            for result in (first, c.export()):
                assert list(result) == ["$"]
                c = _store(settings)
                c.load(result)
                assert c.get("node") == creds

        @pytest.mark.it('encrypts unchanged credentials on re-export - user key, no existing credentials')
        def test_reexport_user_key(self):
            self._export_unchanged(DictSettings({"credentialSecret": KEY}), {})

        @pytest.mark.it('encrypts unchanged credentials on re-export - default key, no existing credentials')
        def test_reexport_default_key(self):
            settings = DictSettings()
            self._export_unchanged(settings, {})
            assert "_credentialSecret" in settings.values

        @pytest.mark.it('does not revert to originally loaded credentials on re-export')
        def test_reexport_keeps_the_new_credentials(self):
            self._export_unchanged(DictSettings({"credentialSecret": KEY}), CRYPTED)
