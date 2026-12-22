"""Ported specs for the memory context store.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/nodes/context/memory_spec.js`
(v5.0.12). Like the local file-system port, the tests drive the store through the
`pnex_flow.ContextStore` bridge (`crates/pymod/src/context.rs`), which wraps the very
`MemoryContextStore` the runtime uses.

Node-RED's memory store has a synchronous form and a callback form of the same operations. The
Rust store has one form, `async`, so both the `sync` and the `async` describe blocks await it:
the observable behaviour (what is stored, what fails) is the same. The callback form passes
`err` first, so upstream's `[undefined, v1, v2]` is the error slot plus the values.

A missing value raises `KeyError` (upstream `undefined`). Setting a property to `undefined`
deletes it upstream: here that is `remove()`. `clean()` takes the runtime's element ids, so
every scope is named with `red_id()`.
"""

import pytest
import pytest_asyncio

from tests import *

NODE_X = red_id('nodeX')
NODE_Y = red_id('nodeY')


@pytest_asyncio.fixture
async def context():
    store = pnex_flow.ContextStore.create('memory', 'memory')
    await store.open()
    yield store
    await store.clean([])
    await store.close()


@pytest.mark.describe('memory')
class TestMemory:

    @pytest.mark.describe('#get/set')
    @pytest.mark.describe('sync')
    class TestGetSetSync:
        @pytest.mark.asyncio
        @pytest.mark.it('should store property')
        async def test_0001(self, context):
            with pytest.raises(KeyError):
                await context.get(NODE_X, 'foo')
            await context.set(NODE_X, 'foo', 'test')
            assert await context.get(NODE_X, 'foo') == 'test'

        @pytest.mark.asyncio
        @pytest.mark.it('should store property - creates parent properties')
        async def test_0002(self, context):
            await context.set(NODE_X, 'foo.bar', 'test')
            assert await context.get(NODE_X, 'foo') == {'bar': 'test'}

        @pytest.mark.asyncio
        @pytest.mark.it('should delete property')
        async def test_0003(self, context):
            await context.set(NODE_X, 'foo.abc.bar1', 'test1')
            await context.set(NODE_X, 'foo.abc.bar2', 'test2')
            assert await context.get(NODE_X, 'foo.abc') == {'bar1': 'test1', 'bar2': 'test2'}
            await context.remove(NODE_X, 'foo.abc.bar1')
            assert await context.get(NODE_X, 'foo.abc') == {'bar2': 'test2'}
            await context.remove(NODE_X, 'foo.abc')
            with pytest.raises(KeyError):
                await context.get(NODE_X, 'foo.abc')
            await context.remove(NODE_X, 'foo')
            with pytest.raises(KeyError):
                await context.get(NODE_X, 'foo')

        @pytest.mark.asyncio
        @pytest.mark.it('should not modify Object.prototype via an unsafe scope')
        async def test_unsafe_scope(self, context):
            await context.set('__proto__', 'polluted', {'user': 'admin'})
            assert await context.get('__proto__', 'polluted') == {'user': 'admin'}
            await context.set('constructor', 'polluted', 'test')
            with pytest.raises(KeyError):
                await context.remove('__proto__', 'hasOwnProperty')
            with pytest.raises(KeyError):
                await context.get(NODE_X, 'polluted')

        @pytest.mark.asyncio
        @pytest.mark.it('should not shared context with other scope')
        async def test_0004(self, context):
            with pytest.raises(KeyError):
                await context.get(NODE_X, 'foo')
            with pytest.raises(KeyError):
                await context.get(NODE_Y, 'foo')
            await context.set(NODE_X, 'foo', 'testX')
            await context.set(NODE_Y, 'foo', 'testY')
            assert await context.get(NODE_X, 'foo') == 'testX'
            assert await context.get(NODE_Y, 'foo') == 'testY'

        @pytest.mark.asyncio
        @pytest.mark.it('should throw the error if the error occurs')
        async def test_0005(self, context):
            with pytest.raises(ValueError):
                await context.set(NODE_X, '.foo', 'test')
            with pytest.raises(ValueError):
                await context.get(NODE_X, '.foo')

        @pytest.mark.asyncio
        @pytest.mark.it('should get multiple values - all known')
        async def test_0006(self, context):
            for key, value in (('one', 'test1'), ('two', 'test2'), ('three', 'test3'), ('four', 'test4')):
                await context.set(NODE_X, key, value)
            assert await context.get_many(NODE_X, ['one', 'two', 'four']) == ['test1', 'test2', 'test4']

        @pytest.mark.asyncio
        @pytest.mark.it('should get multiple values - include unknown')
        async def test_0007(self, context):
            for key, value in (('one', 'test1'), ('two', 'test2'), ('three', 'test3'), ('four', 'test4')):
                await context.set(NODE_X, key, value)
            assert await context.get_many(NODE_X, ['one', 'unknown.with.multiple.levels']) == ['test1', None]

        @pytest.mark.asyncio
        @pytest.mark.it('should throw error if bad key included in multiple keys')
        async def test_0008(self, context):
            for key, value in (('one', 'test1'), ('two', 'test2'), ('three', 'test3'), ('four', 'test4')):
                await context.set(NODE_X, key, value)
            with pytest.raises(RuntimeError):
                await context.get_many(NODE_X, ['one', '.foo', 'three'])

    @pytest.mark.describe('#get/set')
    @pytest.mark.describe('async')
    class TestGetSetAsync:
        @pytest.mark.asyncio
        @pytest.mark.it('should store property')
        async def test_0001(self, context):
            with pytest.raises(KeyError):
                await context.get(NODE_X, 'foo')
            await context.set(NODE_X, 'foo', 'test')
            assert await context.get(NODE_X, 'foo') == 'test'

        @pytest.mark.asyncio
        @pytest.mark.it('should pass the error to callback if the error occurs')
        async def test_0002(self, context):
            with pytest.raises(ValueError):
                await context.set(NODE_X, '.foo', 'test')
            with pytest.raises(ValueError):
                await context.get(NODE_X, '.foo')

        @pytest.mark.asyncio
        @pytest.mark.it('should get multiple values - all known')
        async def test_0003(self, context):
            for key, value in (('one', 'test1'), ('two', 'test2'), ('three', 'test3'), ('four', 'test4')):
                await context.set(NODE_X, key, value)
            assert await context.get_many(NODE_X, ['one', 'two', 'four']) == ['test1', 'test2', 'test4']

        @pytest.mark.asyncio
        @pytest.mark.it('should get multiple values - include unknown')
        async def test_0004(self, context):
            for key, value in (('one', 'test1'), ('two', 'test2'), ('three', 'test3'), ('four', 'test4')):
                await context.set(NODE_X, key, value)
            assert await context.get_many(NODE_X, ['one', 'unknown']) == ['test1', None]

        @pytest.mark.asyncio
        @pytest.mark.it('should throw error if bad key included in multiple keys')
        async def test_0005(self, context):
            for key, value in (('one', 'test1'), ('two', 'test2'), ('three', 'test3'), ('four', 'test4')):
                await context.set(NODE_X, key, value)
            with pytest.raises(RuntimeError):
                await context.get_many(NODE_X, ['one', '.foo', 'three'])

    @pytest.mark.describe('#keys')
    @pytest.mark.describe('sync')
    class TestKeysSync:
        @pytest.mark.asyncio
        @pytest.mark.it('should enumerate context keys')
        async def test_0001(self, context):
            assert await context.keys(NODE_X) == []
            await context.set(NODE_X, 'foo', 'bar')
            assert await context.keys(NODE_X) == ['foo']
            await context.set(NODE_X, 'abc.def', 'bar')
            keys = await context.keys(NODE_X)
            assert len(keys) == 2
            assert keys[1] == 'abc'

        @pytest.mark.asyncio
        @pytest.mark.it('should enumerate context keys in each scopes')
        async def test_0002(self, context):
            assert await context.keys(NODE_X) == []
            assert await context.keys(NODE_Y) == []
            await context.set(NODE_X, 'foo', 'bar')
            await context.set(NODE_Y, 'hoge', 'piyo')
            assert await context.keys(NODE_X) == ['foo']
            assert await context.keys(NODE_Y) == ['hoge']

        @pytest.mark.asyncio
        @pytest.mark.it('should enumerate global context keys')
        async def test_0003(self, context):
            assert await context.keys('global') == []
            await context.set('global', 'foo', 'bar')
            assert await context.keys('global') == ['foo']
            await context.set('global', 'abc.def', 'bar')
            keys = await context.keys('global')
            assert len(keys) == 2
            assert keys[1] == 'abc'

        @pytest.mark.asyncio
        @pytest.mark.it('should not return specific keys as global context keys')
        async def test_0004(self, context):
            await context.set('global', 'set', 'bar')
            await context.set('global', 'get', 'bar')
            await context.set('global', 'keys', 'bar')
            assert await context.keys('global') == []

    @pytest.mark.describe('#keys')
    @pytest.mark.describe('async')
    class TestKeysAsync:
        @pytest.mark.asyncio
        @pytest.mark.it('should enumerate context keys')
        async def test_0001(self, context):
            assert await context.keys(NODE_X) == []
            await context.set(NODE_X, 'foo', 'bar')
            assert await context.keys(NODE_X) == ['foo']
            await context.set(NODE_X, 'abc.def', 'bar')
            keys = await context.keys(NODE_X)
            assert len(keys) == 2
            assert keys[1] == 'abc'

    @pytest.mark.describe('#delete')
    class TestDelete:
        @pytest.mark.asyncio
        @pytest.mark.it('should delete context')
        async def test_0001(self, context):
            await context.set(NODE_X, 'foo', 'abc')
            await context.set(NODE_Y, 'foo', 'abc')
            assert await context.get(NODE_X, 'foo') == 'abc'
            assert await context.get(NODE_Y, 'foo') == 'abc'
            await context.delete(NODE_X)
            with pytest.raises(KeyError):
                await context.get(NODE_X, 'foo')
            assert await context.get(NODE_Y, 'foo') == 'abc'

    @pytest.mark.describe('#clean')
    class TestClean:
        @pytest.mark.asyncio
        @pytest.mark.it('should clean unnecessary context')
        async def test_0001(self, context):
            await context.set(NODE_X, 'foo', 'abc')
            await context.set(NODE_Y, 'foo', 'abc')
            await context.clean([])
            with pytest.raises(KeyError):
                await context.get(NODE_X, 'foo')
            with pytest.raises(KeyError):
                await context.get(NODE_Y, 'foo')

        @pytest.mark.asyncio
        @pytest.mark.it('should not clean active context')
        async def test_0002(self, context):
            await context.set(NODE_X, 'foo', 'abc')
            await context.set(NODE_Y, 'foo', 'abc')
            await context.clean([NODE_X])
            assert await context.get(NODE_X, 'foo') == 'abc'
            with pytest.raises(KeyError):
                await context.get(NODE_Y, 'foo')

        @pytest.mark.asyncio
        @pytest.mark.it('should not clean global context')
        async def test_0003(self, context):
            await context.set('global', 'foo', 'abc')
            assert await context.get('global', 'foo') == 'abc'
            await context.clean(['global'])
            assert await context.get('global', 'foo') == 'abc'
