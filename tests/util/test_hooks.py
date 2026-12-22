"""Ported specs for the Node-RED hooks module (`RED.hooks`).

Upstream: `3rd-party/node-red/test/unit/@node-red/util/lib/hooks_spec.js` (v5.0.12). The module is
`pnex_flow_core::runtime::hooks`, with Python handlers through the bridge (`hooks_add`, ...).
`hooks_trigger` is the promise API: upstream's callback API gives the same result to a callback,
so the tests of the callback API await the promise. A handler runs on a runtime thread, not on
the event loop: a JavaScript timer is `loop.call_later` through `call_soon_threadsafe`.
"""

import asyncio

import pytest

from tests import *

hooks = pnex_flow


@pytest.fixture(autouse=True)
def clear_hooks():
    hooks.hooks_clear()
    yield
    hooks.hooks_clear()


def push(tag, result=None):
    def handler(payload):
        payload["order"].append(tag)
        return result
    return handler


def timer():
    """A 30 ms timer on the loop of the test, for a handler on a runtime thread."""
    loop = asyncio.get_running_loop()
    return lambda callback: loop.call_soon_threadsafe(loop.call_later, 0.03, callback)


@pytest.mark.describe("util/hooks")
class TestHooks:

    @pytest.mark.asyncio
    @pytest.mark.it("allows a hook to be registered")
    async def test_register(self):
        called_with = []
        assert hooks.hooks_has("onSend") is False
        hooks.hooks_add("onSend", lambda payload: called_with.append(payload))
        assert hooks.hooks_has("onSend") is True
        data = {"a": 1}
        assert await hooks.hooks_trigger("onSend", data) is None
        assert called_with[0] is data

    @pytest.mark.it("rejects invalid hook id")
    def test_invalid_id(self):
        with pytest.raises(RuntimeError):
            hooks.hooks_add("foo", lambda payload: None)

    @pytest.mark.asyncio
    @pytest.mark.it("calls hooks in the order they were registered")
    async def test_order(self):
        hooks.hooks_add("onSend", push("A"))
        hooks.hooks_add("onSend", push("B"))
        data = {"order": []}
        await hooks.hooks_trigger("onSend", data)
        assert data["order"] == ["A", "B"]

    @pytest.mark.it("does not allow multiple hooks with same id.label")
    def test_same_label(self):
        assert hooks.hooks_has("onSend.one") is False
        assert hooks.hooks_has("onSend") is False
        hooks.hooks_add("onSend.one", push("A"))
        assert hooks.hooks_has("onSend.one") is True
        assert hooks.hooks_has("onSend") is True
        with pytest.raises(RuntimeError):
            hooks.hooks_add("onSend.one", push("B"))

    @pytest.mark.asyncio
    @pytest.mark.it("removes labelled hook")
    async def test_remove_labelled(self):
        assert not hooks.hooks_has("onSend.A")
        assert not hooks.hooks_has("onSend.B")
        assert not hooks.hooks_has("onSend")
        hooks.hooks_add("onSend.A", push("A"))
        assert hooks.hooks_has("onSend.A")
        assert not hooks.hooks_has("onSend.B")
        assert hooks.hooks_has("onSend")
        hooks.hooks_add("onSend.B", push("B"))
        assert hooks.hooks_has("onSend.A")
        assert hooks.hooks_has("onSend.B")
        assert hooks.hooks_has("onSend")
        hooks.hooks_remove("onSend.A")
        assert not hooks.hooks_has("onSend.A")
        assert hooks.hooks_has("onSend.B")
        assert hooks.hooks_has("onSend")
        data = {"order": []}
        await hooks.hooks_trigger("onSend", data)
        assert data["order"] == ["B"]
        hooks.hooks_remove("onSend.B")
        assert not hooks.hooks_has("onSend.A")
        assert not hooks.hooks_has("onSend.B")
        assert not hooks.hooks_has("onSend")

    @pytest.mark.it("cannot remove unlabelled hook")
    def test_remove_unlabelled(self):
        hooks.hooks_add("onSend", push("A"))
        with pytest.raises(RuntimeError):
            hooks.hooks_remove("onSend")

    @pytest.mark.asyncio
    @pytest.mark.it("removes all hooks with same label")
    async def test_remove_label(self):
        hooks.hooks_add("onSend.A", push("A"))
        hooks.hooks_add("onSend.B", push("B"))
        hooks.hooks_add("preRoute.A", push("C"))
        hooks.hooks_add("preRoute.B", push("D"))
        data = {"order": []}
        await hooks.hooks_trigger("onSend", data)
        assert data["order"] == ["A", "B"]
        await hooks.hooks_trigger("preRoute", data)
        assert data["order"] == ["A", "B", "C", "D"]
        data["order"] = []
        hooks.hooks_remove("*.A")
        await hooks.hooks_trigger("onSend", data)
        assert data["order"] == ["B"]
        await hooks.hooks_trigger("preRoute", data)
        assert data["order"] == ["B", "D"]

    @pytest.mark.asyncio
    @pytest.mark.it("allows a hook to remove itself whilst being called")
    async def test_remove_itself(self):
        data = {"order": []}
        hooks.hooks_add("onSend.A", push("A"))
        hooks.hooks_add("onSend.B", lambda payload: hooks.hooks_remove("*.B"))
        hooks.hooks_add("onSend.C", push("C"))
        hooks.hooks_add("onSend.D", push("D"))
        assert await hooks.hooks_trigger("onSend", data) is None
        assert data["order"] == ["A", "C", "D"]

    @pytest.mark.asyncio
    @pytest.mark.it("allows a hook to remove itself and others whilst being called")
    async def test_remove_itself_and_others(self):
        data = {"order": []}

        def remove_b_and_c(payload):
            hooks.hooks_remove("*.B")
            hooks.hooks_remove("*.C")

        hooks.hooks_add("onSend.A", push("A"))
        hooks.hooks_add("onSend.B", remove_b_and_c)
        hooks.hooks_add("onSend.C", push("C"))
        hooks.hooks_add("onSend.D", push("D"))
        assert await hooks.hooks_trigger("onSend", data) is None
        assert data["order"] == ["A", "D"]

    @pytest.mark.asyncio
    @pytest.mark.it("halts execution on return false")
    async def test_halt_on_false(self):
        hooks.hooks_add("onSend.A", push("A", False))
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        assert await hooks.hooks_trigger("onSend", data) is False
        assert data["order"] == ["A"]

    @pytest.mark.asyncio
    @pytest.mark.it("halts execution on thrown error")
    async def test_halt_on_error(self):
        def fail(payload):
            payload["order"].append("A")
            raise Exception("error")

        hooks.hooks_add("onSend.A", fail)
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        with pytest.raises(RuntimeError) as err:
            await hooks.hooks_trigger("onSend", data)
        assert err.value.hook == "onSend"
        assert data["order"] == ["A"]

    @pytest.mark.asyncio
    @pytest.mark.it("handler can use callback function")
    async def test_callback(self):
        later = timer()
        def handler(payload, done):
            def fire():
                payload["order"].append("A")
                done()
            later(fire)

        hooks.hooks_add("onSend.A", handler)
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        assert await hooks.hooks_trigger("onSend", data) is None
        assert data["order"] == ["A", "B"]

    @pytest.mark.asyncio
    @pytest.mark.it("handler can use callback function - halt execution")
    async def test_callback_halt(self):
        later = timer()
        def handler(payload, done):
            def fire():
                payload["order"].append("A")
                done(False)
            later(fire)

        hooks.hooks_add("onSend.A", handler)
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        assert await hooks.hooks_trigger("onSend", data) is False
        assert data["order"] == ["A"]

    @pytest.mark.asyncio
    @pytest.mark.it("handler can use callback function - halt on error")
    async def test_callback_error(self):
        later = timer()
        def handler(payload, done):
            later(lambda: done(Exception("test error")))

        hooks.hooks_add("onSend.A", handler)
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        with pytest.raises(RuntimeError, match="test error"):
            await hooks.hooks_trigger("onSend", data)
        assert data["order"] == []

    @pytest.mark.asyncio
    @pytest.mark.it("handler be an async function")
    async def test_async(self):
        async def handler(payload):
            await asyncio.sleep(0.03)
            payload["order"].append("A")

        hooks.hooks_add("onSend.A", handler)
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        assert await hooks.hooks_trigger("onSend", data) is None
        assert data["order"] == ["A", "B"]

    @pytest.mark.asyncio
    @pytest.mark.it("handler be an async function - halt execution")
    async def test_async_halt(self):
        async def handler(payload):
            await asyncio.sleep(0.03)
            payload["order"].append("A")
            return False

        hooks.hooks_add("onSend.A", handler)
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        assert await hooks.hooks_trigger("onSend", data) is False
        assert data["order"] == ["A"]

    @pytest.mark.asyncio
    @pytest.mark.it("handler be an async function - halt on error")
    async def test_async_error(self):
        async def handler(payload):
            await asyncio.sleep(0.03)
            raise Exception("test error")

        hooks.hooks_add("onSend.A", handler)
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        with pytest.raises(RuntimeError, match="test error"):
            await hooks.hooks_trigger("onSend", data)
        assert data["order"] == []

    @pytest.mark.asyncio
    @pytest.mark.it("handler can use callback function - promise API")
    async def test_promise(self):
        later = timer()
        def handler(payload, done):
            def fire():
                payload["order"].append("A")
                done()
            later(fire)

        hooks.hooks_add("onSend.A", handler)
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        await hooks.hooks_trigger("onSend", data)
        assert data["order"] == ["A", "B"]

    @pytest.mark.asyncio
    @pytest.mark.it("handler can halt execution - promise API")
    async def test_promise_halt(self):
        later = timer()
        def handler(payload, done):
            def fire():
                payload["order"].append("A")
                done(False)
            later(fire)

        hooks.hooks_add("onSend.A", handler)
        hooks.hooks_add("onSend.B", push("B"))
        data = {"order": []}
        await hooks.hooks_trigger("onSend", data)
        assert data["order"] == ["A"]

    @pytest.mark.asyncio
    @pytest.mark.it("handler can halt execution on error - promise API")
    async def test_promise_error(self):
        def handler(payload, done):
            raise Exception("error")

        hooks.hooks_add("onSend.A", handler)
        hooks.hooks_add("onSend.B", push("B"))
        with pytest.raises(RuntimeError):
            await hooks.hooks_trigger("onSend", {"order": []})
