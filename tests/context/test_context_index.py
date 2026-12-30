"""Ported specs for the context module.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/nodes/context/index_spec.js`
(v5.0.12). The upstream spec drives the context module directly. These tests use two paths:

* The module operations (`get`, `getFlowContext`, `delete`, `clean`, `clear`, `close`,
  `listStores`) go through the `pnex_flow.ContextManager` bridge (`crates/pymod/src/context.rs`).
  A value that is not set reads as `None`. `unset(key)` is `set(key, undefined)`.
* The JavaScript API of a context object (argument forms, callbacks, key checks, hidden `flow` and
  `global`) runs in a function node, which sees the same objects as user code.

The sinon stub stores of upstream are the `test` store provider (`context/recording.rs`): it
records each call, which `take_context_store_calls()` returns as `[store, method, args]`. The
store name tells `testPlugin` (store `test`) from `testPlugin2` (store `default`). The settings
use the PNeX Flow form: `runtime.context = {default, stores: {name: {provider, ...}}}`.
"""

import os
import shutil

import pytest

from tests import *

RESOURCES_DIR = os.path.abspath(os.path.join(os.path.dirname(__file__), '..', 'resources', 'context'))

# The scopes of the function node "1" on the tab "0" that `run_js` deploys.
FLOW_SCOPE = '0000000000000000'
NODE_SCOPE = '0000000000000001:' + FLOW_SCOPE


def storage(stores: dict, default: str | None = None, **settings) -> dict:
    context = {'stores': stores}
    if default is not None:
        context['default'] = default
    return {'runtime': {'context': context}, **settings}


CONTEXT_STORAGE = storage({'test': {'provider': 'test'}})
CONTEXT_DEFAULT_STORAGE = storage({'default': {'provider': 'test'}, 'test': {'provider': 'test'}})
CONTEXT_ALIAS = storage({'test': {'provider': 'test'}}, default='test')
MEMORY_STORAGE = storage({'memory': {'provider': 'memory'}})


def store_calls(*methods) -> list:
    """The recorded calls, without `open` and `close` unless they are asked for."""
    methods = methods or ('get', 'set', 'keys', 'delete', 'clean')
    return [call for call in pnex_flow.take_context_store_calls() if call[1] in methods]


@pytest.fixture(autouse=True)
def fresh_calls():
    pnex_flow.take_context_store_calls()
    yield
    pnex_flow.take_context_store_calls()
    shutil.rmtree(RESOURCES_DIR, ignore_errors=True)


async def run_js(body: str, config: dict) -> object:
    """Run `body` in a function node and return the payload of the message it sends."""
    flows = [
        {'id': '0', 'type': 'tab'},
        {'id': '1', 'type': 'function', 'z': '0', 'func': body, 'wires': [['2']]},
        {'id': '2', 'type': 'test-once', 'z': '0'},
    ]
    msgs = await run_flow_with_msgs_ntimes(flows, [{'payload': None}], 1, config=config)
    return msgs[0]['payload']


async def manager(config: dict | None = None):
    cm = pnex_flow.ContextManager(config)
    await cm.open()
    return cm


@pytest.mark.describe('context')
class TestContext:

    @pytest.mark.describe('local memory')
    class TestLocalMemory:

        @pytest.mark.asyncio
        @pytest.mark.it('stores local property')
        async def test_0001(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            context1 = cm.get('1', 'flowA')
            assert await context1.get('foo') is None
            await context1.set('foo', 'test')
            assert await context1.get('foo') == 'test'

        @pytest.mark.asyncio
        @pytest.mark.it('stores local property - creates parent properties')
        async def test_0002(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            context1 = cm.get('1', 'flowA')
            await context1.set('foo.bar', 'test')
            assert await context1.get('foo') == {'bar': 'test'}

        @pytest.mark.asyncio
        @pytest.mark.it('deletes local property')
        async def test_0003(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            context1 = cm.get('1', 'flowA')
            await context1.set('foo.abc.bar1', 'test1')
            await context1.set('foo.abc.bar2', 'test2')
            assert await context1.get('foo.abc') == {'bar1': 'test1', 'bar2': 'test2'}
            await context1.unset('foo.abc.bar1')
            assert await context1.get('foo.abc') == {'bar2': 'test2'}
            await context1.unset('foo.abc')
            assert await context1.get('foo.abc') is None
            await context1.unset('foo')
            assert await context1.get('foo') is None

        @pytest.mark.asyncio
        @pytest.mark.it('stores flow property')
        async def test_0004(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            context1 = cm.get('1', 'flowA')
            assert await context1.flow.get('foo') is None
            await context1.flow.set('foo', 'test')
            assert await context1.flow.get('foo') == 'test'

        @pytest.mark.asyncio
        @pytest.mark.it('stores global property')
        async def test_0005(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            context1 = cm.get('1', 'flowA')
            assert await context1.global_.get('foo') is None
            await context1.global_.set('foo', 'test')
            assert await context1.global_.get('foo') == 'test'

        @pytest.mark.asyncio
        @pytest.mark.it('keeps local context local')
        async def test_0006(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            context1 = cm.get('1', 'flowA')
            context2 = cm.get('2', 'flowA')
            assert await context1.get('foo') is None
            assert await context2.get('foo') is None
            await context1.set('foo', 'test')
            assert await context1.get('foo') == 'test'
            assert await context2.get('foo') is None

        @pytest.mark.asyncio
        @pytest.mark.it('flow context accessible to all flow nodes')
        async def test_0007(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            context1 = cm.get('1', 'flowA')
            context2 = cm.get('2', 'flowA')
            assert await context1.flow.get('foo') is None
            assert await context2.flow.get('foo') is None
            await context1.flow.set('foo', 'test')
            assert await context1.flow.get('foo') == 'test'
            assert await context2.flow.get('foo') == 'test'

        @pytest.mark.asyncio
        @pytest.mark.it('flow context not shared to nodes on other flows')
        async def test_0008(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            cm.get_flow_context('flowB')
            context1 = cm.get('1', 'flowA')
            context2 = cm.get('2', 'flowB')
            assert await context1.flow.get('foo') is None
            assert await context2.flow.get('foo') is None
            await context1.flow.set('foo', 'test')
            assert await context1.flow.get('foo') == 'test'
            assert await context2.flow.get('foo') is None

        @pytest.mark.asyncio
        @pytest.mark.it('global context shared to all nodes')
        async def test_0009(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            cm.get_flow_context('flowB')
            context1 = cm.get('1', 'flowA')
            context2 = cm.get('2', 'flowB')
            assert await context1.global_.get('foo') is None
            assert await context2.global_.get('foo') is None
            await context1.global_.set('foo', 'test')
            assert await context1.global_.get('foo') == 'test'
            assert await context2.global_.get('foo') == 'test'

        @pytest.mark.asyncio
        @pytest.mark.it('context.flow/global are not enumerable')
        async def test_0010(self):
            body = 'return {payload: [Object.keys(context).length, Object.keys(context.flow).length,' \
                   ' Object.keys(context.global).length]};'
            assert await run_js(body, None) == [0, 0, 0]

        @pytest.mark.asyncio
        @pytest.mark.it('context.flow/global cannot be deleted')
        async def test_0011(self):
            body = 'delete context.flow; const f = context.flow !== undefined;' \
                   ' delete context.global; return {payload: [f, context.global !== undefined]};'
            assert await run_js(body, None) == [True, True]

        @pytest.mark.asyncio
        @pytest.mark.it('deletes context')
        async def test_0012(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            context = cm.get('1', 'flowA')
            assert await context.get('foo') is None
            await context.set('foo', 'abc')
            assert await context.get('foo') == 'abc'
            await cm.delete('1', 'flowA')
            context = cm.get('1', 'flowA')
            assert await context.get('foo') is None

        @pytest.mark.asyncio
        @pytest.mark.it('deletes global context')
        async def test_0013(self):
            cm = await manager({'functionGlobalContext': {'foo': 'bar'}})
            global_context_a = cm.get('global')
            assert await global_context_a.get('foo') == 'bar'
            await global_context_a.set('another', 'value')
            await cm.delete('global')
            global_context_b = cm.get('global')
            assert await global_context_b.get('foo') == 'bar'
            assert await global_context_b.get('another') is None

        @pytest.mark.asyncio
        @pytest.mark.it('enumerates context keys - sync')
        async def test_0014(self):
            cm = await manager()
            cm.get_flow_context('flowA')
            context = cm.get('1', 'flowA')
            assert await context.keys() == []
            await context.set('foo', 'bar')
            keys = await context.keys()
            assert keys == ['foo']
            await context.set('abc.def', 'bar')
            keys = await context.keys()
            assert len(keys) == 2
            assert keys[1] == 'abc'

        @pytest.mark.asyncio
        @pytest.mark.it('enumerates context keys - async')
        async def test_0015(self):
            body = '''
            const out = [];
            context.keys(function(err, keys) {
                out.push(keys);
                context.set("foo", "bar");
                context.keys(function(err, keys) {
                    out.push(keys);
                    context.set("abc.def", "bar");
                    context.keys(function(err, keys) { out.push(keys); });
                });
            });
            return {payload: out};
            '''
            assert await run_js(body, None) == [[], ['foo'], ['foo', 'abc']]

        @pytest.mark.asyncio
        @pytest.mark.it('should enumerate only context keys when GlobalContext was given - sync')
        async def test_0016(self):
            cm = await manager({'functionGlobalContext': {'foo': 'bar'}})
            cm.get_flow_context('flowA')
            context = cm.get('1', 'flowA')
            await context.global_.set('foo2', 'bar2')
            assert await context.global_.keys() == ['foo', 'foo2']

        @pytest.mark.asyncio
        @pytest.mark.it('should enumerate only context keys when GlobalContext was given - async')
        async def test_0017(self):
            body = '''
            let out;
            context.global.set("foo2", "bar2");
            context.global.keys(function(err, keys) { out = keys; });
            return {payload: out};
            '''
            config = {**TEST_PNEX_FLOW_CONFIG, 'functionGlobalContext': {'foo': 'bar'}}
            assert await run_js(body, config) == ['foo', 'foo2']

        @pytest.mark.asyncio
        @pytest.mark.it('returns functionGlobalContext value if store value undefined')
        async def test_0018(self):
            cm = await manager({'functionGlobalContext': {'foo': 'bar'}})
            cm.get_flow_context('flowA')
            context = cm.get('1', 'flowA')
            assert await context.global_.get('foo') == 'bar'

        @pytest.mark.asyncio
        @pytest.mark.it('returns functionGlobalContext sub-value if store value undefined')
        async def test_0019(self):
            cm = await manager({'functionGlobalContext': {'foo': {'bar': 123}}})
            cm.get_flow_context('flowA')
            context = cm.get('1', 'flowA')
            assert await context.global_.get('foo.bar') == 123

        @pytest.mark.asyncio
        @pytest.mark.it('does not modify Object.prototype via an unsafe flow id')
        async def test_unsafe_flow_id(self):
            cm = await manager()
            flow = cm.get_flow_context('__proto__')
            await flow.set('polluted', 'test')
            assert await flow.get('polluted') == 'test'
            cm.get_flow_context('constructor')
            await cm.get('1', 'constructor').flow.set('polluted', 'test2')
            assert await cm.get_flow_context('__proto__').get('polluted') == 'test'
            assert await cm.get_flow_context('flowA').get('polluted') is None

        @pytest.mark.describe('$parent')
        class TestParent:

            @staticmethod
            async def flows():
                cm = await manager()
                flow_a = cm.get_flow_context('flowA')
                flow_b = cm.get_flow_context('flowB', 'flowA')
                cm.get('0', 'flowA')
                return cm, flow_a, flow_b, cm.get('1', 'flowB')

            @pytest.mark.asyncio
            @pytest.mark.it('should get undefined for $parent without key')
            async def test_0020(self):
                cm, _, _, context1 = await self.flows()
                assert await context1.get('$parent') is None

            @pytest.mark.asyncio
            @pytest.mark.it('should get undefined for $parent of root')
            async def test_0021(self):
                cm, _, _, context1 = await self.flows()
                assert await context1.flow.get('$parent.$parent.K') is None

            @pytest.mark.asyncio
            @pytest.mark.it('should get undefined for $parent of root - callback')
            async def test_0022(self):
                # The flow of a subflow instance is `flowB`, the tab that holds it is `flowA`.
                sf, fn, inst = red_id('ctx-sf'), red_id('ctx-sf-fn'), red_id('ctx-sf-inst')
                body = '''
                let out;
                flow.set("$parent.K", "v");
                flow.get("$parent.$parent.K", function(err, result) {
                    out = [err === undefined, result === undefined];
                });
                return {payload: out.concat([flow.get("$parent.K")])};
                '''
                flows = [
                    {'id': '0', 'type': 'tab'},
                    {'id': sf, 'type': 'subflow', 'name': 'sf', 'in': [{'wires': [{'id': fn}]}],
                     'out': [{'wires': [{'id': fn, 'port': 0}]}]},
                    {'id': fn, 'type': 'function', 'z': sf, 'func': body, 'wires': [[]]},
                    {'id': inst, 'type': f'subflow:{sf}', 'z': '0', 'wires': [['2']]},
                    {'id': '2', 'type': 'test-once', 'z': '0'},
                ]
                msgs = await run_flow_with_msgs_ntimes(flows, [{'nid': inst, 'msg': {'payload': None}}], 1)
                assert msgs[0]['payload'] == [True, True, 'v']

            @pytest.mark.asyncio
            @pytest.mark.it('should get value in $parent')
            async def test_0023(self):
                cm, flow_a, _, context1 = await self.flows()
                await flow_a.set('K', 'v')
                assert await context1.flow.get('$parent.K') == 'v'

            @pytest.mark.asyncio
            @pytest.mark.it('should set value in $parent')
            async def test_0024(self):
                cm, flow_a, _, context1 = await self.flows()
                await context1.flow.set('$parent.K', 'v')
                assert await flow_a.get('K') == 'v'

            @pytest.mark.asyncio
            @pytest.mark.it('should not contain $parent in keys')
            async def test_0025(self):
                cm, flow_a, _, context1 = await self.flows()
                await context1.get('$parent')
                await flow_a.set('K0', 'v0')
                await context1.set('K1', 'v1')
                assert await context1.keys() == ['K1']

        @pytest.mark.describe('clear')
        class TestClear:

            @pytest.mark.asyncio
            @pytest.mark.it('clears all context')
            async def test_0026(self):
                cm = await manager({'functionGlobalContext': {'foo': 'bar'}})
                global_context_a = cm.get('global')
                assert await global_context_a.get('foo') == 'bar'
                await global_context_a.set('another', 'value')
                flow_context_a = cm.get_flow_context('flowA')
                await flow_context_a.set('foo', 'abc')
                assert await flow_context_a.get('foo') == 'abc'
                await cm.clear()
                global_context_b = cm.get_flow_context('global')
                assert await global_context_b.get('foo') == 'bar'
                assert await global_context_b.get('another') is None
                flow_context_a = cm.get_flow_context('flowA')
                assert await flow_context_a.get('foo') is None

    @pytest.mark.describe('external context storage')
    class TestExternalContextStorage:

        @pytest.mark.describe('load modules')
        class TestLoadModules:

            @pytest.mark.asyncio
            @pytest.mark.it('should call open()')
            async def test_0027(self):
                await manager(CONTEXT_DEFAULT_STORAGE)
                calls = store_calls('open')
                assert ['test', 'open', []] in calls
                assert ['default', 'open', []] in calls

            @pytest.mark.asyncio
            @pytest.mark.it('should load memory module')
            async def test_0028(self):
                await manager(storage({'memory': {'provider': 'memory'}}))

            @pytest.mark.asyncio
            @pytest.mark.it('should load localfilesystem module')
            async def test_0029(self):
                await manager(storage({'file': {'provider': 'localfilesystem', 'dir': RESOURCES_DIR}}))

            @pytest.mark.asyncio
            @pytest.mark.it('should ignore reserved storage name `_`')
            async def test_0030(self):
                cm = await manager(storage({'_': {'provider': 'test'}}))
                cm.get_flow_context('flow')
                context = cm.get('1', 'flow')
                await context.set('foo', 'bar', '_')
                await context.get('foo', '_')
                await context.keys('_')
                assert store_calls() == []

            @pytest.mark.it('should fail when using invalid store name')
            def test_0031(self):
                # The settings reader refuses the space before the name check does.
                with pytest.raises(RuntimeError):
                    pnex_flow.ContextManager(storage({'Invalid name': {'provider': 'test'}}))

            @pytest.mark.it('should fail when using invalid sign character')
            def test_0032(self):
                with pytest.raises(RuntimeError, match='Invalid context store name'):
                    pnex_flow.ContextManager(storage({'abc-123': {'provider': 'test'}}))

            @pytest.mark.it('should fail when using invalid default context')
            def test_0033(self):
                with pytest.raises(RuntimeError, match='Invalid default context store'):
                    pnex_flow.ContextManager(storage({}, default='noexist'))

            @pytest.mark.it('should fail for the storage with no module')
            def test_0034(self):
                # An empty settings table is dropped when the settings are read, so the store has an
                # option here, but no provider.
                with pytest.raises(RuntimeError):
                    pnex_flow.ContextManager(storage({'test': {'dir': RESOURCES_DIR}}))

            @pytest.mark.it('should fail to load non-existent module')
            def test_0035(self):
                with pytest.raises(RuntimeError, match='Unknown context store provider'):
                    pnex_flow.ContextManager(storage({'file': {'provider': 'nonexistent'}}))

            @pytest.mark.it('should fail to load invalid module')
            def test_0036(self):
                with pytest.raises(RuntimeError, match='invalid plugin was loaded.'):
                    pnex_flow.ContextManager(
                        storage({'test': {'provider': 'test', 'fail_create': 'invalid plugin was loaded.'}}))

        @pytest.mark.describe('close modules')
        class TestCloseModules:

            @pytest.mark.asyncio
            @pytest.mark.it('should call close()')
            async def test_0037(self):
                cm = await manager(CONTEXT_DEFAULT_STORAGE)
                await cm.close()
                calls = store_calls('close')
                assert ['test', 'close', []] in calls
                assert ['default', 'close', []] in calls

        @pytest.mark.describe('store context')
        class TestStoreContext:

            # `cb` records an error: the stub stores of upstream never call it.
            CB = 'const errors = []; const cb = function(err) { if (err) errors.push(err.message); };'

            @pytest.mark.asyncio
            @pytest.mark.it('should store local property to external context storage')
            async def test_0038(self):
                body = self.CB + 'context.set("foo","bar","test",cb); context.get("foo","test",cb);' \
                                 ' context.keys("test",cb); return {payload: errors};'
                assert await run_js(body, CONTEXT_STORAGE) == []
                calls = store_calls()
                assert ['test', 'set', [NODE_SCOPE, 'foo', 'bar']] in calls
                assert ['test', 'get', [NODE_SCOPE, 'foo']] in calls
                assert ['test', 'keys', [NODE_SCOPE]] in calls

            @pytest.mark.asyncio
            @pytest.mark.it('should store flow property to external context storage')
            async def test_0039(self):
                body = self.CB + 'context.flow.set("foo","bar","test",cb); context.flow.get("foo","test",cb);' \
                                 ' context.flow.keys("test",cb); return {payload: errors};'
                assert await run_js(body, CONTEXT_STORAGE) == []
                calls = store_calls()
                assert ['test', 'set', [FLOW_SCOPE, 'foo', 'bar']] in calls
                assert ['test', 'get', [FLOW_SCOPE, 'foo']] in calls
                assert ['test', 'keys', [FLOW_SCOPE]] in calls

            @pytest.mark.asyncio
            @pytest.mark.it('should store global property to external context storage')
            async def test_0040(self):
                body = self.CB + 'context.global.set("foo","bar","test",cb); context.global.get("foo","test",cb);' \
                                 ' context.global.keys("test",cb); return {payload: errors};'
                assert await run_js(body, CONTEXT_STORAGE) == []
                calls = store_calls()
                assert ['test', 'set', ['global', 'foo', 'bar']] in calls
                assert ['test', 'get', ['global', 'foo']] in calls
                assert ['test', 'keys', ['global']] in calls

            async def assert_default_store(self, body, value='bar'):
                assert await run_js(self.CB + body + ' return {payload: errors};', CONTEXT_DEFAULT_STORAGE) == []
                calls = store_calls()
                assert [c for c in calls if c[0] == 'test'] == []
                assert ['default', 'set', [NODE_SCOPE, 'foo', value]] in calls
                assert ['default', 'get', [NODE_SCOPE, 'foo']] in calls
                assert ['default', 'keys', [NODE_SCOPE]] in calls

            @pytest.mark.asyncio
            @pytest.mark.it('should store data to the default context when non-existent context storage was specified')
            async def test_0041(self):
                await self.assert_default_store(
                    'context.set("foo","bar","nonexist",cb); context.get("foo","nonexist",cb);'
                    ' context.keys("nonexist",cb);')

            @pytest.mark.asyncio
            @pytest.mark.it('should use the default context')
            async def test_0042(self):
                await self.assert_default_store(
                    'context.set("foo","bar","default",cb); context.get("foo","default",cb);'
                    ' context.keys("default",cb);')

            @pytest.mark.asyncio
            @pytest.mark.it('should use the alias of default context')
            async def test_0043(self):
                await self.assert_default_store(
                    'context.set("foo","alias",cb); context.get("foo",cb); context.keys(cb);', 'alias')

            @pytest.mark.asyncio
            @pytest.mark.it('should allow the store name to be provide in the key')
            async def test_0044(self):
                body = 'context.set("#:(test)::foo","bar"); context.get("#:(test)::foo"); return {payload: 1};'
                await run_js(body, CONTEXT_DEFAULT_STORAGE)
                calls = store_calls()
                assert [c for c in calls if c[0] == 'default'] == []
                assert ['test', 'set', [NODE_SCOPE, 'foo', 'bar']] in calls
                assert ['test', 'get', [NODE_SCOPE, 'foo']] in calls

            @pytest.mark.asyncio
            @pytest.mark.it('should use default as the alias of other context')
            async def test_0045(self):
                body = self.CB + 'context.set("foo","alias",cb); context.get("foo",cb); context.keys(cb);' \
                                 ' return {payload: errors};'
                assert await run_js(body, CONTEXT_ALIAS) == []
                calls = store_calls()
                assert ['test', 'set', [NODE_SCOPE, 'foo', 'alias']] in calls
                assert ['test', 'get', [NODE_SCOPE, 'foo']] in calls
                assert ['test', 'keys', [NODE_SCOPE]] in calls

            @pytest.mark.asyncio
            @pytest.mark.it('should not throw an error using undefined storage for local context')
            async def test_0046(self):
                body = self.CB + 'context.get("local","nonexist",cb); return {payload: errors};'
                assert await run_js(body, CONTEXT_STORAGE) == []

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error using undefined storage for flow context')
            async def test_0047(self):
                # Upstream's title says "throw", but its body expects no error.
                body = self.CB + 'context.flow.get("flow","nonexist",cb); return {payload: errors};'
                assert await run_js(body, CONTEXT_STORAGE) == []

            @pytest.mark.asyncio
            @pytest.mark.it('should return functionGlobalContext value as a default - synchronous')
            async def test_0048(self):
                body = '''
                const out = [context.global.get("foo")];
                context.global.set("foo", "new value");
                out.push(context.global.foo, context.global.get("foo"));
                return {payload: out};
                '''
                config = {**MEMORY_STORAGE, 'functionGlobalContext': {'foo': 456}}
                assert await run_js(body, config) == [456, 456, 'new value']

            @pytest.mark.asyncio
            @pytest.mark.it('should return functionGlobalContext value as a default - async')
            async def test_0049(self):
                body = '''
                const out = [];
                context.global.get("foo", function(err, v) {
                    out.push(err === undefined, v);
                    context.global.set("foo", "new value", function(err) {
                        out.push(err === undefined, context.global.foo);
                        context.global.get("foo", function(err, v) { out.push(v); });
                    });
                });
                return {payload: out};
                '''
                config = {**MEMORY_STORAGE, 'functionGlobalContext': {'foo': 456}}
                assert await run_js(body, config) == [True, 456, True, 456, 'new value']

            @pytest.mark.asyncio
            @pytest.mark.it('should return multiple values if key is an array')
            async def test_0050(self):
                body = '''
                let out;
                context.set("foo1", "bar1", "memory");
                context.set("foo2", "bar2", "memory");
                context.get(["foo1", "foo2", "foo3"], "memory", function(err, foo1, foo2, foo3) {
                    out = [err === undefined, foo1, foo2, foo3 === undefined];
                });
                return {payload: out};
                '''
                assert await run_js(body, MEMORY_STORAGE) == [True, 'bar1', 'bar2', True]

            @pytest.mark.asyncio
            @pytest.mark.it('should return multiple functionGlobalContext values if key is an array')
            async def test_0051(self):
                body = '''
                let out;
                context.global.get(["foo1", "foo2.bar", "foo3"], "memory", function(err, foo1, foo2, foo3) {
                    out = [err === undefined, foo1, foo2, foo3 === undefined];
                });
                return {payload: out};
                '''
                config = {**MEMORY_STORAGE, 'functionGlobalContext': {'foo1': 456, 'foo2': {'bar': 789}}}
                assert await run_js(body, config) == [True, 456, 789, True]

            @pytest.mark.asyncio
            @pytest.mark.it('should return an error if an error occurs in getting multiple store values')
            async def test_0052(self):
                body = '''
                let out;
                context.global.get(["foo1", "foo2", "foo3"], "memory", function(err) { out = err.message; });
                return {payload: out};
                '''
                config = storage({'test': {'provider': 'test', 'get_errors': ['error2']}})
                assert await run_js(body, config) == 'error2'

            @pytest.mark.asyncio
            @pytest.mark.it('should return a first error if some errors occur in getting multiple store values')
            async def test_0053(self):
                body = '''
                let out;
                context.get(["foo1", "foo2", "foo3"], "memory", function(err) { out = err.message; });
                return {payload: out};
                '''
                config = storage({'test': {'provider': 'test', 'get_errors': ['error1', None, 'error3']}})
                assert await run_js(body, config) == 'error1'

            @pytest.mark.asyncio
            @pytest.mark.it('should store multiple properties if key and value are arrays')
            async def test_0054(self):
                body = '''
                let out;
                context.set(["foo1", "foo2", "foo3"], ["bar1", "bar2", "bar3"], "memory", function(err) {
                    context.get(["foo1", "foo2", "foo3"], "memory", function(err, foo1, foo2, foo3) {
                        out = [foo1, foo2, foo3];
                    });
                });
                return {payload: out};
                '''
                assert await run_js(body, MEMORY_STORAGE) == ['bar1', 'bar2', 'bar3']

            @pytest.mark.asyncio
            @pytest.mark.it('should deletes multiple properties')
            async def test_0055(self):
                body = '''
                const out = [];
                context.set(["foo1", "foo2", "foo3"], ["bar1", "bar2", "bar3"], "memory", function(err) {
                    context.get(["foo1", "foo2", "foo3"], "memory", function(err, foo1, foo2, foo3) {
                        out.push(foo1, foo2, foo3);
                        context.set(["foo1", "foo2", "foo3"], new Array(3), "memory", function(err) {
                            context.get(["foo1", "foo2", "foo3"], "memory", function(err, foo1, foo2, foo3) {
                                out.push(foo1 === undefined, foo2 === undefined, foo3 === undefined);
                            });
                        });
                    });
                });
                return {payload: out};
                '''
                assert await run_js(body, MEMORY_STORAGE) == ['bar1', 'bar2', 'bar3', True, True, True]

            async def set_then_read(self, values: str):
                body = '''
                let out;
                context.set(["foo1", "foo2", "foo3"], %s, "memory", function(err) {
                    context.keys(function(err, keys) {
                        context.get(["foo1", "foo2", "foo3"], "memory", function(err, foo1, foo2, foo3) {
                            out = [keys, foo1, foo2, foo3];
                        });
                    });
                });
                return {payload: out};
                ''' % values
                return await run_js(body, MEMORY_STORAGE)

            @pytest.mark.asyncio
            @pytest.mark.it('should use null for missing values if the value array is shorter than the key array')
            async def test_0056(self):
                assert await self.set_then_read('["bar1", "bar2"]') == [['foo1', 'foo2', 'foo3'], 'bar1', 'bar2', None]

            @pytest.mark.asyncio
            @pytest.mark.it('should use null for missing values if the value is not array')
            async def test_0057(self):
                assert await self.set_then_read('"bar1"') == [['foo1', 'foo2', 'foo3'], 'bar1', None, None]

            @pytest.mark.asyncio
            @pytest.mark.it('should ignore the extra values if the value array is longer than the key array')
            async def test_0058(self):
                assert await self.set_then_read('["bar1", "bar2", "bar3", "ignored"]') == \
                    [['foo1', 'foo2', 'foo3'], 'bar1', 'bar2', 'bar3']

            @pytest.mark.asyncio
            @pytest.mark.it('should return an error if an error occurs in storing multiple values')
            async def test_0059(self):
                body = '''
                let out;
                context.set(["foo1", "foo2", "foo3"], ["bar1", "bar2", "bar3"], "memory", function(err) {
                    out = err.message;
                });
                return {payload: out};
                '''
                config = storage({'test': {'provider': 'test', 'set_errors': ['error2']}})
                assert await run_js(body, config) == 'error2'

            async def throws(self, call: str) -> bool:
                body = 'try { %s; return {payload: false}; } catch (err) { return {payload: true}; }' % call
                return await run_js(body, MEMORY_STORAGE)

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error if callback of context.get is not a function')
            async def test_0060(self):
                assert await self.throws('context.get("foo", "memory", "callback")')

            @pytest.mark.asyncio
            @pytest.mark.it('should not throw an error if callback of context.get is not specified')
            async def test_0061(self):
                assert not await self.throws('context.get("foo", "memory")')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error if callback of context.set is not a function')
            async def test_0062(self):
                assert await self.throws('context.set("foo", "bar", "memory", "callback")')

            @pytest.mark.asyncio
            @pytest.mark.it('should not throw an error if callback of context.set is not specified')
            async def test_0063(self):
                assert not await self.throws('context.set("foo", "bar", "memory")')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error if callback of context.keys is not a function')
            async def test_0064(self):
                assert await self.throws('context.keys("memory", "callback")')

            @pytest.mark.asyncio
            @pytest.mark.it('should not throw an error if callback of context.keys is not specified')
            async def test_0065(self):
                assert not await self.throws('context.keys("memory")')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.get if key is empty string')
            async def test_0066(self):
                assert await self.throws('context.get("")')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.get if key is an object')
            async def test_0067(self):
                assert await self.throws('context.get({})')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.get if key is a number')
            async def test_0068(self):
                assert await self.throws('context.get(1)')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.get if key array contains an empty string')
            async def test_0069(self):
                assert await self.throws('context.get(["ok1", "", "ok2"])')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.get if key array contains an object')
            async def test_0070(self):
                assert await self.throws('context.get(["ok1", {}, "ok2"])')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.get if key array contains a number')
            async def test_0071(self):
                assert await self.throws('context.get(["ok1", 1, "ok2"])')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.set if key is empty string')
            async def test_0072(self):
                assert await self.throws('context.set("", 1)')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.set if key is an object')
            async def test_0073(self):
                assert await self.throws('context.set({}, 1)')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.set if key is a number')
            async def test_0074(self):
                assert await self.throws('context.set(1, 1)')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.set if key array contains an empty string')
            async def test_0075(self):
                assert await self.throws('context.set(["ok1", "", "ok2"], 1)')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.set if key array contains an object')
            async def test_0076(self):
                assert await self.throws('context.set(["ok1", {}, "ok2"], 1)')

            @pytest.mark.asyncio
            @pytest.mark.it('should throw an error in context.set if key array contains a number')
            async def test_0077(self):
                assert await self.throws('context.set(["ok1", 1, "ok2"], 1)')

            @pytest.mark.asyncio
            @pytest.mark.it('should have an err set in callback for invalid key in context.get')
            async def test_0078(self):
                body = 'let out; context.get("", function(err) { out = !!err; }); return {payload: out};'
                assert await run_js(body, MEMORY_STORAGE) is True

            @pytest.mark.asyncio
            @pytest.mark.it('should have an err set in callback for invalid key in context.set')
            async def test_0079(self):
                body = 'let out; context.set("", "value", function(err) { out = !!err; }); return {payload: out};'
                assert await run_js(body, MEMORY_STORAGE) is True

        @pytest.mark.describe('listStores')
        class TestListStores:

            @pytest.mark.it('should list context storages')
            def test_0080(self):
                cm = pnex_flow.ContextManager(CONTEXT_DEFAULT_STORAGE)
                assert cm.list_stores() == {'default': 'default', 'stores': ['default', 'test']}

            @pytest.mark.it('should list context storages without default storage')
            def test_0081(self):
                cm = pnex_flow.ContextManager(CONTEXT_STORAGE)
                assert cm.list_stores() == {'default': 'test', 'stores': ['test']}

        @pytest.mark.describe('delete context')
        class TestDeleteContext:

            @pytest.mark.asyncio
            @pytest.mark.it('should not call delete() when external context storage is used')
            async def test_0082(self):
                cm = await manager(CONTEXT_DEFAULT_STORAGE)
                cm.get('flowA')
                await cm.delete('flowA')
                assert store_calls('delete') == []

        @pytest.mark.describe('clean context')
        class TestCleanContext:

            @pytest.mark.asyncio
            @pytest.mark.it('should call clean()')
            async def test_0083(self):
                cm = await manager(CONTEXT_DEFAULT_STORAGE)
                await cm.clean([])
                calls = store_calls('clean')
                assert ['test', 'clean', [[]]] in calls
                assert ['default', 'clean', [[]]] in calls


# Not an upstream spec: Node-RED 5.0.12 gives the old value (node-red#4106).
@pytest.mark.asyncio
async def test_4106_a_property_deleted_from_a_seeded_value_stays_deleted():
    cm = await manager({'functionGlobalContext': {'foo': {'bar': 123, 'old': 1}}})
    cm.get_flow_context('flowA')
    context = cm.get('1', 'flowA').global_
    assert await context.get('foo.old') == 1
    await context.set('foo', {'bar': 124})
    assert await context.get('foo.bar') == 124
    assert await context.get('foo.old') is None
