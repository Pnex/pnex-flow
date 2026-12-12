"""Run the real web server for network-node specs."""
import asyncio
from contextlib import asynccontextmanager
import json
import os
from pathlib import Path
import socket
import tempfile


READY_TIMEOUT = 20


class RuntimeUrl(str):
    pass


@asynccontextmanager
async def websocket_runtime(flow, settings=None, args=()):
    """A `pnex-flow` process for `flow`, with the Node-RED `settings` of its `[web]` table.

    The tests that use it need `pytest.mark.timeout(READY_TIMEOUT + ...)`: the 5 s default is
    shorter than the start of the binary on a loaded machine.
    """
    root = Path(__file__).resolve().parents[3]
    binary = root / 'target' / os.getenv('PNEX_FLOW_BUILD_TARGET', '') / os.getenv('PNEX_FLOW_BUILD_PROFILE', 'debug') / ('pnex-flow.exe' if os.name == 'nt' else 'pnex-flow')
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        port = probe.getsockname()[1]
    with tempfile.TemporaryDirectory(prefix='pnex-flow-ws-') as folder:
        path = Path(folder) / 'flows.json'
        path.write_text(json.dumps(flow).replace("$WS_BASE", f"ws://127.0.0.1:{port}"), encoding='utf-8')
        if settings:
            import tomlkit
            (Path(folder) / 'pnex-flow.toml').write_text(tomlkit.dumps({'web': settings}), encoding='utf-8')
        process = await asyncio.create_subprocess_exec(str(binary), 'run', str(path), '--bind', f'127.0.0.1:{port}', '--home', folder, '-v', '2', *args, stdout=asyncio.subprocess.DEVNULL, stderr=asyncio.subprocess.PIPE)
        # Drain logs concurrently so the server cannot block on a full pipe.
        runtime = RuntimeUrl(f'ws://127.0.0.1:{port}')
        runtime.logs = []
        async def read_logs():
            while line := await process.stderr.readline():
                runtime.logs.append(line.decode(errors='replace'))
            return ''.join(runtime.logs).encode()
        logs = asyncio.create_task(read_logs())
        try:
            # Ready when the flows started: the server listens before the flows start. The bound
            # is long because a loaded machine starts the debug binary slowly; an exit fails at once.
            deadline = asyncio.get_running_loop().time() + READY_TIMEOUT
            while not any('Started flows' in line for line in runtime.logs):
                if process.returncode is not None or logs.done():
                    raise RuntimeError('PNeX Flow exited before it was ready:\n' + (await logs).decode(errors='replace'))
                if asyncio.get_running_loop().time() > deadline:
                    raise TimeoutError('PNeX Flow web server did not become ready:\n' + ''.join(runtime.logs))
                await asyncio.sleep(.02)
            yield runtime
        finally:
            if process.returncode is None:
                process.terminate()
            await process.wait()
            await logs
