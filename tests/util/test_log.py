"""Ported specs for the Node-RED log module.

Upstream: `3rd-party/node-red/test/unit/@node-red/util/lib/log_spec.js` (v5.0.10). The module is
`pnex_flow_core::runtime::red_log`. Upstream stubs `console.log`: here the bridge captures the
console lines (`log_capture`). Upstream adds JavaScript objects as handlers: here a recording
Rust handler does the same (`log_add_recorder`).
"""

import json

import pytest

from tests import *

METRIC = 99
INFO = 40


@pytest.fixture(autouse=True)
def console():
    """Upstream `beforeEach`/`afterEach`: stub the console, init with level metric and metrics on."""
    pnex_flow.log_capture(True)
    pnex_flow.log_init({"logging": {"console": {"level": "metric", "metrics": True}}})
    yield
    pnex_flow.log_capture(False)
    pnex_flow.log_init()


def lines():
    """The console lines so far; the capture goes on."""
    return pnex_flow.log_capture(True)


def emit_all():
    for level in ("error", "warn", "info", "debug", "trace"):
        pnex_flow.log_level(level, f"This is a{'n' if level in ('error', 'info') else ''} {level}")
    pnex_flow.log_log({"level": METRIC, "msg": "testMetric"})


def called_with(captured, text):
    return any(text in line for line in captured)


@pytest.mark.describe('@node-red/util/log')
class TestLog:

    @pytest.mark.it('it can raise an error')
    def test_error(self):
        pnex_flow.log_level("error", "This is an error")
        assert called_with(lines(), "[error] This is an error")

    @pytest.mark.it('it can raise a trace')
    def test_trace(self):
        pnex_flow.log_level("trace", "This is a trace")
        assert called_with(lines(), "[trace] This is a trace")

    @pytest.mark.it('it can raise a debug')
    def test_debug(self):
        pnex_flow.log_level("debug", "This is a debug")
        assert called_with(lines(), "[debug] This is a debug")

    @pytest.mark.it('it can raise a info')
    def test_info(self):
        pnex_flow.log_level("info", "This is an info")
        assert called_with(lines(), "[info] This is an info")

    @pytest.mark.it('it can raise a warn')
    def test_warn(self):
        pnex_flow.log_level("warn", "This is a warn")
        assert called_with(lines(), "[warn] This is a warn")

    @pytest.mark.it('it can raise a metric')
    def test_metric(self):
        pnex_flow.log_log({"level": METRIC, "nodeid": "testid", "event": "node.test.testevent", "msgid": "12345",
                           "value": "the metric payload"})
        [line] = lines()
        assert "[metric]" in line
        body = json.loads(line.split("[metric] ")[1])
        assert body["nodeid"] == "testid"
        assert body["event"] == "node.test.testevent"
        assert body["msgid"] == "12345"
        assert body["value"] == "the metric payload"
        assert "timestamp" in body
        assert body["level"] == METRIC

    @pytest.mark.it('it checks metrics are enabled')
    def test_metrics_enabled(self):
        assert pnex_flow.log_metric() is True
        pnex_flow.log_init({"logging": {"console": {"level": "info", "metrics": False}}})
        assert pnex_flow.log_metric() is False

    @pytest.mark.it('it logs node type and name if provided')
    def test_node_type_and_name(self):
        pnex_flow.log_log({"level": INFO, "type": "nodeType", "msg": "test", "name": "nodeName", "id": "nodeId"})
        [line] = lines()
        assert "[nodeType:nodeName]" in line

    @pytest.mark.it('it logs node type and id if no name provided')
    def test_node_type_and_id(self):
        pnex_flow.log_log({"level": INFO, "type": "nodeType", "msg": "test", "id": "nodeId"})
        [line] = lines()
        assert "[nodeType:nodeId]" in line

    @pytest.mark.it('ignores lower level messages and metrics')
    def test_ignores_lower_and_metrics(self):
        pnex_flow.log_init({"logging": {"console": {"level": "warn", "metrics": False}}})
        emit_all()
        captured = lines()
        assert called_with(captured, "[error] This is an error")
        assert called_with(captured, "[warn] This is a warn")
        assert not called_with(captured, "[info] This is an info")
        assert not called_with(captured, "[debug] This is a debug")
        assert not called_with(captured, "[trace] This is a trace")
        assert not called_with(captured, "[metric] ")

    @pytest.mark.it('ignores lower level messages but accepts metrics')
    def test_ignores_lower_accepts_metrics(self):
        pnex_flow.log_init({"logging": {"console": {"level": "log", "metrics": True}}})
        emit_all()
        captured = lines()
        assert called_with(captured, "[error] This is an error")
        assert called_with(captured, "[warn] This is a warn")
        assert called_with(captured, "[info] This is an info")
        assert not called_with(captured, "[debug] This is a debug")
        assert not called_with(captured, "[trace] This is a trace")
        assert called_with(captured, "[metric] ")

    @pytest.mark.it('default settings set to INFO and metrics off')
    def test_defaults(self):
        pnex_flow.log_init({"logging": {}})
        emit_all()
        captured = lines()
        assert called_with(captured, "[error] This is an error")
        assert called_with(captured, "[warn] This is a warn")
        assert called_with(captured, "[info] This is an info")
        assert not called_with(captured, "[debug] This is a debug")
        assert not called_with(captured, "[trace] This is a trace")
        assert not called_with(captured, "[metric] ")

    @pytest.mark.it('no logger used if custom logger handler does not exist')
    def test_custom_logger_without_handler(self):
        pnex_flow.log_init({"logging": {"customLogger": {"level": "trace", "metrics": True}}})
        emit_all()
        assert lines() == []

    @pytest.mark.it('add a custom log handler directly')
    def test_add_handler(self):
        pnex_flow.log_init({})
        one, two = pnex_flow.log_add_recorder(), pnex_flow.log_add_recorder()
        emit_all()
        assert len(pnex_flow.log_recorded(one)) == 6
        assert len(pnex_flow.log_recorded(two)) == 6

    @pytest.mark.it('remove a custom log handler directly')
    def test_remove_handler(self):
        pnex_flow.log_init({})
        one, two = pnex_flow.log_add_recorder(), pnex_flow.log_add_recorder()
        pnex_flow.log_level("info", "This is an info")
        assert (len(pnex_flow.log_recorded(one)), len(pnex_flow.log_recorded(two))) == (1, 1)
        pnex_flow.log_remove_recorder(two)
        pnex_flow.log_level("info", "This is an info")
        assert (len(pnex_flow.log_recorded(one)), len(pnex_flow.log_recorded(two))) == (2, 1)
        pnex_flow.log_remove_recorder(one)
        pnex_flow.log_level("info", "This is an info")
        assert (len(pnex_flow.log_recorded(one)), len(pnex_flow.log_recorded(two))) == (2, 1)

    @pytest.mark.it('it can log without exception')
    def test_log_without_exception(self):
        # Upstream gives an object whose toString throws: a JSON object cannot, so this checks
        # that an object with no `message` logs without an error.
        pnex_flow.log_level("info", {"mystrangeobj": "hello"})
        assert called_with(lines(), "[info] [object Object]")

    @pytest.mark.it('it can log an object but use .message')
    def test_log_object_message(self):
        pnex_flow.log_level("info", {"message": "my special message", "mystrangeobj": "hello"})
        assert called_with(lines(), "my special message")
