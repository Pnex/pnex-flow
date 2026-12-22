"""Ported specs for the runtime settings.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/settings_spec.js` (v5.0.12).
The tests drive `pnex_flow.RuntimeSettings` (`crates/pymod/src/settings.rs`), which wraps the
`Settings` of the runtime (`crates/core/src/runtime/settings.rs`). The local settings are a dict,
read with `get`. The storage stub is a Python object with `get_settings()` and
`save_settings(dict)`. An error is a `RuntimeError` with the upstream message.
`export_node_settings` returns the dict, because the bridge cannot change it in place.
"""

import copy

import pytest

from tests import *


class Storage:
    """A storage that keeps what it saves, and counts the saves."""

    def __init__(self, settings=None, can_save=True):
        self.settings = copy.deepcopy(settings) if settings is not None else {}
        self.saved = None
        self.save_count = 0
        self.can_save = can_save

    def get_settings(self):
        return copy.deepcopy(self.settings)

    def save_settings(self, settings):
        if not self.can_save:
            raise RuntimeError('storage.saveSettings is not a function')
        self.save_count += 1
        self.saved = copy.deepcopy(settings)
        self.settings = copy.deepcopy(settings)


def _settings(local):
    return pnex_flow.RuntimeSettings(local)


@pytest.mark.describe('runtime/settings')
class TestRuntimeSettings:

    @pytest.mark.it('wraps the user settings as read-only properties')
    def test_wraps_the_user_settings_as_read_only_properties(self):
        settings = _settings({"a": 123, "b": "test", "c": [1, 2, 3]})
        assert settings.available() is False
        assert settings.get('a') == 123
        assert settings.get('b') == 'test'
        assert settings.get('c') == [1, 2, 3]
        with pytest.raises(RuntimeError, match="Property 'a' is read-only"):
            settings.set('a', 456)
        with pytest.raises(RuntimeError, match='Settings not available'):
            settings.get('unknown')
        with pytest.raises(RuntimeError):
            settings.set('unknown', 456)

    @pytest.mark.it('loads global settings from storage')
    def test_loads_global_settings_from_storage(self):
        storage = Storage({"globalA": 789})
        settings = _settings({"a": 123, "b": "test", "c": [1, 2, 3]})
        assert settings.available() is False
        with pytest.raises(RuntimeError):
            settings.get('unknown')
        settings.load(storage)
        assert settings.available() is True
        assert settings.get('globalA') == 789
        settings.set('globalA', 'abc')
        assert storage.saved['globalA'] == 'abc'
        assert storage.save_count == 1
        settings.set('globalA', 'abc')
        assert storage.saved['globalA'] == 'abc'
        # setting to existing value should not trigger save
        assert storage.save_count == 1

    @pytest.mark.it('removes persistent settings when reset')
    def test_removes_persistent_settings_when_reset(self):
        settings = _settings({"a": 123, "b": "test", "c": [1, 2, 3]})
        settings.load(Storage({"d": 1}))
        assert settings.get('a') == 123
        assert settings.get('d') == 1
        settings.reset()
        assert settings.available() is False
        assert settings.local_keys() == []
        for name in ('a', 'c', 'd'):
            with pytest.raises(RuntimeError, match='Settings not available'):
                settings.get(name)

    @pytest.mark.it('registers node settings and exports them')
    def test_registers_node_settings_and_exports_them(self):
        settings = _settings({})
        settings.register_node_settings("inject", {"injectColor": {"value": "red", "exportable": True},
                                                   "injectSize": {"value": "100", "exportable": True}})
        settings.register_node_settings("mqtt", {"mqttColor": {"value": "purple", "exportable": False},
                                                 "mqttSize": {"value": "50", "exportable": True}})
        settings.register_node_settings("http request", {"httpRequest1": {"value": "a1", "exportable": True}})
        settings.register_node_settings("  http--request<> ", {"httpRequest2": {"value": "a2", "exportable": True}})
        settings.register_node_settings("_http_request_", {"httpRequest3": {"value": "a3", "exportable": True}})
        settings.register_node_settings("mQtT", {"mQtTColor": {"value": "purple", "exportable": True}})
        settings.register_node_settings("abc123", {"abc123": {"value": "def456", "exportable": True}})
        settings.register_node_settings("noValue", {"noValueHasValue": {"value": "123", "exportable": True},
                                                    "noValueNoValue": {"exportable": True}})
        safe = settings.export_node_settings({})
        assert safe['injectColor'] == 'red'
        assert safe['injectSize'] == '100'
        assert 'mqttColor' not in safe
        assert safe['mqttSize'] == '50'
        assert safe['httpRequest1'] == 'a1'
        assert safe['httpRequest2'] == 'a2'
        assert safe['httpRequest3'] == 'a3'
        assert safe['mQtTColor'] == 'purple'
        assert safe['abc123'] == 'def456'
        assert safe['noValueHasValue'] == '123'
        assert 'noValueNoValue' not in safe

    @pytest.mark.it('prohibits registering the property whose name do not start with type name')
    def test_prohibits_registering_the_property_whose_name_do_not_start_with_type_name(self):
        settings = _settings({})
        with pytest.raises(RuntimeError, match="Registered invalid property name 'color'"):
            settings.register_node_settings("inject", {"color": {"value": "red", "exportable": True}})
        with pytest.raises(RuntimeError):
            settings.register_node_settings("_a_b_1_", {"ab1Color": {"value": "red", "exportable": True}})
        with pytest.raises(RuntimeError):
            settings.register_node_settings("AB2", {"AB2Color": {"value": "red", "exportable": True}})
        with pytest.raises(RuntimeError):
            settings.register_node_settings("abcDef", {"abcColor": {"value": "red", "exportable": True}})
        safe = settings.export_node_settings({})
        for name in ("color", "ab1Color", "AB2Color", "abcColor"):
            assert name not in safe

    @pytest.mark.it('overwrites node settings with user settings')
    def test_overwrites_node_settings_with_user_settings(self):
        settings = _settings({"injectColor": "green", "mqttColor": "yellow", "abColor": [1, 2, 3]})
        settings.register_node_settings("inject", {"injectColor": {"value": "red", "exportable": True}})
        settings.register_node_settings("ab", {"abColor": {"value": "red", "exportable": False}})
        safe = settings.export_node_settings({})
        assert safe['injectColor'] == 'green'
        assert 'mqttColor' not in safe
        assert 'abColor' not in safe

    @pytest.mark.it('disables/enables node settings')
    def test_disables_enables_node_settings(self):
        settings = _settings({})
        settings.register_node_settings("inject", {"injectColor": {"value": "red", "exportable": True}})
        settings.register_node_settings("mqtt", {"mqttColor": {"value": "purple", "exportable": True}})
        settings.register_node_settings("http request", {"httpRequestColor": {"value": "yellow", "exportable": True}})
        safe = settings.export_node_settings({})
        assert safe == {"injectColor": "red", "mqttColor": "purple", "httpRequestColor": "yellow"}
        settings.disable_node_settings(["inject", "mqtt"])
        safe = settings.export_node_settings({})
        assert safe == {"httpRequestColor": "yellow"}
        settings.enable_node_settings(["inject"])
        safe = settings.export_node_settings({})
        assert safe == {"injectColor": "red", "httpRequestColor": "yellow"}

    @pytest.mark.it('delete global setting')
    def test_delete_global_setting(self):
        settings = _settings({"a": 1})
        settings.load(Storage({"b": 2}))
        assert settings.get('a') == 1
        assert settings.get('b') == 2
        settings.delete('b')
        assert settings.get('b') is None

    @pytest.mark.it('refused to delete local setting')
    def test_refused_to_delete_local_setting(self):
        settings = _settings({"a": 1})
        settings.load(Storage({"b": 2}, can_save=False))
        assert settings.get('a') == 1
        assert settings.get('b') == 2
        with pytest.raises(RuntimeError, match="Property 'a' is read-only"):
            settings.delete('a')

    @pytest.mark.it('get user settings')
    def test_get_user_settings(self):
        user_settings = {"admin": {"a": 1}}
        settings = _settings(user_settings)
        settings.load(Storage({"a": 1, "users": user_settings}))
        result = settings.get_user_settings('admin')
        assert result == user_settings['admin']
        # Check it has been cloned
        assert result is not user_settings['admin']

    @pytest.mark.it('set user settings')
    def test_set_user_settings(self):
        user_settings = {"admin": {"a": 1}}
        storage = Storage({"c": 3, "users": user_settings})
        settings = _settings(user_settings)
        settings.load(storage)
        settings.set_user_settings('admin', {"b": 2})
        assert storage.saved['c'] == 3
        assert storage.saved['users'] == {"admin": {"b": 2}}
