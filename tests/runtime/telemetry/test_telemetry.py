"""Ported specs for the update check (telemetry).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/telemetry/index_spec.js` (v5.0.12).
The tests drive `pnex_flow.Telemetry` (`crates/pymod/src/settings.rs`), which wraps the
`Telemetry` of the runtime (`crates/core/src/runtime/telemetry.rs`). The upstream mock runtime
has one settings object: here `telemetry` is a local setting (the configuration file) and
`telemetryEnabled` a global one (the storage). `messages()` gives the `runtime.log.debug` texts.
"""

import re

import pytest

from tests import *
from tests.runtime.test_settings import Storage


def _runtime(local=None, stored=None):
    settings = pnex_flow.RuntimeSettings(local or {})
    storage = Storage(stored or {})
    settings.load(storage)
    return settings, storage


@pytest.mark.describe('telemetry')
class TestTelemetry:

    @pytest.mark.it('Disables telemetry with no settings present')
    def test_disables_telemetry_with_no_settings_present(self):
        settings, _ = _runtime()
        telemetry = pnex_flow.Telemetry(settings, '5.0.9')
        assert telemetry.messages() == []
        # Returns undefined as we don't know either way
        assert telemetry.is_enabled() is None
        telemetry.stop()

    @pytest.mark.it('Runtime settings - enable')
    def test_runtime_settings_enable(self):
        settings, _ = _runtime({"telemetry": {"enabled": True}})
        telemetry = pnex_flow.Telemetry(settings, '5.0.9')
        assert telemetry.is_enabled() is True
        assert len(telemetry.messages()) == 1
        assert re.search('Telemetry enabled', telemetry.messages()[0])
        telemetry.stop()

    @pytest.mark.it('Runtime settings - disable')
    def test_runtime_settings_disable(self):
        settings, _ = _runtime({"telemetry": {"enabled": False}})
        telemetry = pnex_flow.Telemetry(settings, '5.0.9')
        # Returns false, not undefined
        assert telemetry.is_enabled() is False
        assert telemetry.messages() == []
        telemetry.stop()

    @pytest.mark.it('User settings - enable overrides runtime settings')
    def test_user_settings_enable_overrides_runtime_settings(self):
        settings, _ = _runtime({"telemetry": {"enabled": False}}, {"telemetryEnabled": True})
        telemetry = pnex_flow.Telemetry(settings, '5.0.9')
        assert telemetry.is_enabled() is True
        assert len(telemetry.messages()) == 1
        assert re.search('Telemetry enabled', telemetry.messages()[0])
        telemetry.stop()

    @pytest.mark.it('User settings - disable overrides runtime settings')
    def test_user_settings_disable_overrides_runtime_settings(self):
        settings, _ = _runtime({"telemetry": {"enabled": True}}, {"telemetryEnabled": False})
        telemetry = pnex_flow.Telemetry(settings, '5.0.9')
        assert telemetry.is_enabled() is False
        assert telemetry.messages() == []
        telemetry.stop()

    @pytest.mark.it('Can enable/disable telemetry')
    def test_can_enable_disable_telemetry(self):
        settings, storage = _runtime()
        telemetry = pnex_flow.Telemetry(settings, '5.0.9')
        assert telemetry.is_enabled() is None
        telemetry.enable()
        assert telemetry.is_enabled() is True
        assert len(telemetry.messages()) == 1
        assert re.search('Telemetry enabled', telemetry.messages()[0])
        assert storage.settings['telemetryEnabled'] is True
        telemetry.disable()
        assert telemetry.is_enabled() is False
        assert len(telemetry.messages()) == 2
        assert re.search('Telemetry disabled', telemetry.messages()[1])
        assert storage.settings['telemetryEnabled'] is False
        telemetry.stop()

    @pytest.mark.it('Locked runtime settings - user setting cannot override')
    def test_locked_user_setting_cannot_override(self):
        settings, _ = _runtime({"telemetry": {"enabled": False, "locked": True}}, {"telemetryEnabled": True})
        telemetry = pnex_flow.Telemetry(settings, '5.0.12')
        assert telemetry.is_locked() is True
        assert telemetry.is_enabled() is False
        assert telemetry.messages() == []
        telemetry.stop()

    @pytest.mark.it('Locked runtime settings - cannot enable telemetry')
    def test_locked_cannot_enable_telemetry(self):
        settings, storage = _runtime({"telemetry": {"enabled": False, "locked": True}})
        telemetry = pnex_flow.Telemetry(settings, '5.0.12')
        telemetry.enable()
        assert telemetry.is_enabled() is False
        assert 'telemetryEnabled' not in storage.settings
        assert len(telemetry.messages()) == 1
        assert not re.search('Telemetry enabled', telemetry.messages()[0])
        telemetry.stop()

    @pytest.mark.it('Locked only applies when telemetry is disabled')
    def test_locked_only_applies_when_disabled(self):
        settings, _ = _runtime({"telemetry": {"enabled": True, "locked": True}}, {"telemetryEnabled": False})
        telemetry = pnex_flow.Telemetry(settings, '5.0.12')
        assert telemetry.is_locked() is False
        assert telemetry.is_enabled() is False
        telemetry.stop()
