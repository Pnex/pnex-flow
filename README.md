<p align="center">
  <a href="https://pnex.io">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://pnex.io/logo-light.png">
      <img src="https://pnex.io/logo.png" alt="PNeX" width="200">
    </picture>
  </a>
</p>

<p align="center">
  <img src="assets/logo.svg" alt="PNeX Flow" width="96">
</p>

<h1 align="center">PNeX Flow</h1>

<h3 align="center">Your Node-RED flows. Native Rust. One small binary.</h3>

<p align="center">
  A flow runtime compatible with Node-RED, by <a href="https://pnex.io">PNeX</a>.<br>
  It includes two flow editors, and runs on edge devices with a fraction of the memory.
</p>

<p align="center">
  <a href="https://github.com/Pnex/pnex-flow/actions/workflows/CICD.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/Pnex/pnex-flow/CICD.yml?branch=main"></a>
  <a href="https://www.rust-lang.org"><img alt="Rust" src="https://img.shields.io/badge/rust-1.88-orange?logo=rust"></a>
  <a href="#compatibility"><img alt="Compatible with Node-RED 5.0.12" src="https://img.shields.io/badge/compatible%20with-Node--RED%205.0.12-blue"></a>
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-green"></a>
</p>

<p align="center">
  <a href="https://pnex.io"><b>PNeX</b></a> ·
  <a href="docs/architecture/overview.md"><b>Docs</b></a> ·
  <a href="docs/architecture/roadmap.md"><b>Roadmap</b></a> ·
  <a href="docs/journal/"><b>Journal</b></a> ·
  <a href="https://github.com/Pnex/pnex-flow/releases"><b>Download</b></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/app-dark.png">
    <img src="assets/readme/app-light.png" alt="A flow in the PNeX Flow App: two groups of nodes, a live node status and the debug messages" width="880">
  </picture>
</p>

---

## What it is

PNeX Flow executes Node-RED `flows.json` files with a runtime in Rust. The editors come with the binary: you design a flow in the browser and deploy it to the same process. You can also start it without the editor (`--headless`) on a small device.

- Native nodes in Rust. Only the `function` node executes JavaScript, in QuickJS.
- One process, one binary, no Node.js at runtime.
- Behaviour checked against the Node-RED spec suite, ported to pytest (`tests/`).
- PNeX Flow is the flow engine of [pnex-rust](https://github.com/Pnex/pnex-rs).

### Two editors, the same flows

| The App, the default | The Node-RED editor, at `/?editor` |
|:---:|:---:|
| <img src="assets/readme/form.png" alt="The form of a switch node in the App, with its rules as a table"> | <img src="assets/readme/editor.png" alt="The same flow in the Node-RED editor"> |
| Written in Rust. Light and dark themes, in English and French | The editor that you know, from Node-RED 5.0.12 |

The two editors open and deploy the same `flows.json`, and one login is for both. The App has groups, subflows, configuration nodes, credentials, undo and live debug messages. [`ui.md`](docs/architecture/ui.md) lists what it does not have yet.

### Speed and memory

Measurements against Node-RED 5.0.12 (Node.js 26), on one core of a VM (AMD EPYC 9555P), with the default options:

| | Node-RED | PNeX Flow |
|---|---|---|
| HTTP requests per second, 100 connections | 51,100 | **102,300** |
| CPU time for each request | 19.6 µs | **9.8 µs** |
| Peak memory during this load | 317 MiB | **18 MiB** |
| Loop of 100,000 steps in a `function` node | **0.9 ms** | 1.4 ms |

These numbers are the medians of 5 repetitions. There is no measurement on an edge device yet. A script that computes for a long time is slower than in Node-RED, because QuickJS does not compile the code. The [journal record](docs/journal/2026-12-23-benchmark-5.0.12.md) gives the conditions, the limits and the raw data.

PNeX Flow is a hard fork of [EdgeLinkd](https://github.com/oldrev/edgelinkd) by Li Wei. It follows Node-RED upstream, not EdgeLinkd (`docs/architecture/overview.md` D2).

## Quick start

**Desktop application**, for Windows, macOS and Linux: install the package from the [releases](https://github.com/Pnex/pnex-flow/releases), then open PNeX Flow. It has its own window and starts the flows. [`packaging.md`](docs/architecture/packaging.md) gives the requirements of each system.

**Docker**, for `amd64` and `arm64`:

```bash
docker run -d --name pnex-flow -p 127.0.0.1:1888:1888 -v pnex-flow:/data ghcr.io/pnex/pnex-flow:<version>
```

**Danger:** set `adminAuth` before you open the port to a network. Without it, each person on the network can change the flows.

**Command line**: download a build for Linux (`x86_64`, `aarch64`, `armv7`) or Windows (`x86_64`) from the [releases](https://github.com/Pnex/pnex-flow/releases), or build it from the source:

```bash
git clone --recursive git@github.com:Pnex/pnex-flow.git
cd pnex-flow
cargo build --release
./target/release/pnex-flow
```

Open <http://127.0.0.1:1888> for the App, or <http://127.0.0.1:1888/?editor> for the Node-RED editor. The flows and the settings are in `~/.pnex-flow`.

Without a command, `pnex-flow` runs with the default options. To set the options, use the `run` command: `pnex-flow run [FLOWS_PATH] --bind <ADDR>`.

| Option of `run` | Effect |
|---|---|
| `[FLOWS_PATH]` | flow file (default `~/.pnex-flow/flows.json`) |
| `--headless` | no editors and no admin API, for production: the `http in` and websocket routes stay on `--bind` |
| `--bind <ADDR>` | address of the editor, the admin API and the node routes (default: `bind` of `pnex-flow.toml`, else `127.0.0.1:1888`) |
| `--threads <N>` | threads that run the flows (default: `runtime.threads` of `pnex-flow.toml`, else 1). More threads give more requests per second and use more CPU and memory |
| `--stop-with-stdin` | stops when the standard input closes, and uses the user directory alone (for the desktop application) |
| `-u, --user-dir <DIR>` | user directory (default `~/.pnex-flow`) |

`pnex-flow --help` lists all commands. The configuration file is `pnex-flow.toml`.

Build requirements: Rust 1.88 and Node.js 22.9 or later (to build the Node-RED editor). The App is in the downloads. In a build from the source, run `task ui` before `cargo build` to include it. Targets: `x86_64` Linux and Windows, `aarch64` and `armv7` Linux.

## Compatibility

PNeX Flow is compatible with Node-RED **5.0.12** (`3rd-party/node-red`). What we ship behaves like Node-RED. What does not fit an embedded budget, we do not offer, and the runtime says so with an error (`docs/architecture/compatibility.md`).

Status on 2026-12-22: **all 3379 upstream spec tests are ported** (`scripts/spec_inventory.py`), 256 of them as skips. A skip is out of scope or an upstream placeholder without a body. A ported test is an `it()` of the Node-RED mocha suite with the same title in pytest (`tests/`).

| Area | Upstream tests | Ported | Of them, skipped | Status |
|---|---:|---:|---:|---|
| Core nodes (`test/nodes`) | 1661 | 1661 | 15 | done |
| `util` | 265 | 265 | 13 | done |
| Runtime nodes (context, credentials, flow helpers) | 326 | 326 | 8 | done |
| Runtime: flows, API, storage, library, settings, telemetry | 560 | 560 | 29 | done |
| Editor API (admin, auth, editor) | 344 | 344 | 49 | done |
| Registry (palette, plugins) | 198 | 198 | 137 | done |
| Other (editor client, start-up) | 25 | 25 | 5 | done |

All core node types of Node-RED have a Rust implementation. The editor client specs run with mocha in Node.js on the editor code that the server serves.

The `http in` and websocket listener routes are on the server of the editor, under `httpNodeRoot`, as in Node-RED.

Out of scope, by decision: npm install of palette modules, the `libs` of the `function` node, `httpNodeMiddleware` and `$moment` in JSONata (they need Node.js). The list with the reasons is in `docs/architecture/compatibility.md`.

The per-test report for the registered nodes is [`tests/REDNODES-SPECS-DIFF.md`](tests/REDNODES-SPECS-DIFF.md) (`task specs`).

## Tests

```bash
cargo test --workspace --features full
task setup     # submodules, Python venv (uv), Node-RED node_modules
task pytest    # cargo build --all, then uv run pytest ./tests -v
```

## Documentation

| Doc | Content |
|---|---|
| [`overview.md`](docs/architecture/overview.md) | lexicon, components, decisions |
| [`compatibility.md`](docs/architecture/compatibility.md) | scope, spec tests, `NotSupported` |
| [`performance.md`](docs/architecture/performance.md) | benchmarks against Node-RED: method, results, next work |
| [`ui.md`](docs/architecture/ui.md) | the App and the Node-RED editor |
| [`packaging.md`](docs/architecture/packaging.md) | desktop application and Docker image |
| [`licensing.md`](docs/architecture/licensing.md) | license, attribution, trademark |
| [`roadmap.md`](docs/architecture/roadmap.md) | what comes next |
| [`docs/journal/`](docs/journal/) | dated records: audits, decisions, tests |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | how to contribute |

## License

Apache License 2.0. See [`LICENSE`](LICENSE) and [`NOTICE`](NOTICE).

Node-RED is a trademark of the OpenJS Foundation. PNeX Flow is compatible with Node-RED. It is not affiliated with or endorsed by the OpenJS Foundation.
