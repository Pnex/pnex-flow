# PNeX Flow

Working notes for humans and AI agents. Read them before your first change. `README.md` is the public page. `docs/architecture/overview.md` is the entry of the docs (lexicon, components, decisions).

## What this is

PNeX Flow is a flow runtime in Rust, compatible with Node-RED, with the Node-RED editor built in. It is a **hard fork** of EdgeLinkd (`oldrev/edgelinkd`, D2): we follow Node-RED upstream, we never merge EdgeLinkd and we never send changes to it. It is also the flow engine of pnex-rust, which vendors it as the submodule `vendor/pnex-flow`.

| Path | Contents |
|---|---|
| `src/` | the `pnex-flow` binary (`run`, `list`, editor or headless) |
| `crates/core/` | the runtime: engine, flows, nodes, context, message model, JS bridge |
| `crates/web/` | admin API and editor server (axum) |
| `crates/macro/` | `#[flow_node]` / `#[global_node]` proc macros (self-registration) |
| `crates/pymod/` | `pnex_flow_pymod`, the Python extension the test suite drives |
| `node-plugins/` | statically linked node plug-ins (`pnex-flow-nodes-*`) |
| `tests/` | pytest port of Node-RED's mocha spec suite |
| `ui/` | the Dioxus 0.8 App in the pnex-rust style, for the web and as the Desktop application (`docs/architecture/packaging.md`): separate workspace, `stable` toolchain (`docs/architecture/ui.md`) |
| `scripts/` | build and packaging helpers, spec coverage audit, Connector generator |
| `Dockerfile` | the Docker image: runtime, App, Editor and Catalog |
| `connectors/` | the Catalog of Connectors: selections (by hand), Manifests and test cases (generated) |
| `3rd-party/node-red/` | pinned Node-RED checkout (submodule, v5.0.12), the behaviour reference |
| `docs/architecture/` | one doc per domain |
| `docs/journal/` | dated records: audits, decisions, tests |

## Name and trademark (D3, permanent rule)

- The product is **PNeX Flow**. Identifiers: `pnex-flow` (binary, crates, repo), `pnex_flow` (Rust and Python), `PnexFlow` (types), `PNEX_FLOW_` (env vars).
- "Node-RED" is a registered trademark of the OpenJS Foundation. Never put it in a product name, a logo or a domain. Write "compatible with Node-RED" (`docs/architecture/licensing.md`).
- Never remove or change a `Copyright` line of EdgeLinkd or Node-RED. Keep `NOTICE`.

## Design philosophy: embedded first, compatible where supported (D1)

PNeX Flow targets **embedded and resource-constrained hardware**. It is compatible with Node-RED, not a clone. A one-to-one copy of all Node-RED features is **not** a goal.

- **What we ship behaves like Node-RED.** For each node, option and property type we offer, the behaviour matches upstream v5.0.12: message semantics, errors and status, editor contract. The ported spec tests in `tests/` check it.
- **What does not fit the budget, we do not offer.** A feature with a high memory or binary-size cost, or that needs the Node.js ecosystem, is out of scope. That is a decision, not a TODO.

This has two results:

1. **The App (`ui/`) is the default flow editor** (D35). The Node-RED editor stays at `/?editor`, as it comes with the release: do not extend it. All that the two editors can produce must work, or fail loudly and at once (deploy error, node error or status, `PnexFlowError::NotSupported`). Never ignore it in silence. Never reinterpret it in silence.
2. **Never fake support.** No `todo!()`, no silent no-op, no stub that returns a plausible value, no option that is accepted and then ignored. The audit of these cases is closed: `docs/journal/2026-12-12-audit-closure.md`.

We keep the scope decisions in these places:

| Place | What it records |
|---|---|
| `docs/architecture/compatibility.md` | scope, out-of-scope list, upgrade procedure |
| `tests/REDNODES-SPECS-DIFF.md` (generated) | spec coverage of the registered nodes |
| `@pytest.mark.skip(reason=...)` in `tests/` | a spec we deliberately do not support |
| `PnexFlowError::NotSupported` at runtime | configuration that is recognised but out of scope |

## Commands

All commands are also tasks: run `task` for the list (`Taskfile.yaml`). Python dependencies are in `pyproject.toml` and `uv.lock`, managed by `uv`.

| Task | Command |
|---|---|
| Set up (submodules, Python venv, Node-RED `node_modules`) | `task setup` |
| Build everything (including the Python extension) | `cargo build --all` |
| Rust tests | `cargo test -p pnex-flow-core` while you iterate, `cargo test --workspace --features full` for the full set |
| Node-RED spec tests (pytest) | `task pytest`, or `uv run pytest ./tests -v` after `cargo build --all` |
| Desktop application for this system | `task desktop` (result in `ui/dist/desktop`) |
| Docker image for this processor | `task docker` |
| Format check (CI gate) | `cargo fmt --check` |
| Lint (CI gate) | `cargo clippy --all-features --tests --all` |
| Spec coverage report | `task specs` (registered nodes), `uv run python scripts/spec_inventory.py` (all upstream specs) |
| Docs lint | `vale sync` one time, then `vale docs/ CLAUDE.md` |

CI (`.github/workflows/CICD.yml`): `fmt-and-check` on each push. The Linux job also builds, runs the Rust tests and `uv run pytest ./tests -v`. Clippy runs for PRs to `main`. Windows and ARM jobs run on schedule or dispatch. Keep all of them green.

`.github/workflows/packages.yml` builds and starts the Desktop application (Windows, macOS, Linux) and the Docker image. It does not start the macOS arm64 package. It runs on a push to `dev-*`, on a `v*` tag and on dispatch. Only a `v*` tag publishes. Ask the user before you push a tag.

The spec coverage report is an **audit of what we support, not a target**. Read its `:x:` rows as "upstream tests for features we do not offer yet".

## Rules

1. **A supported node is not done without its spec tests.** Implement it in Rust *and* port the upstream `it()` tests to pytest, then register the pair in `scripts/specs_diff.json`. Start from the `port-node-red-node` skill (`.claude/skills/port-node-red-node/SKILL.md`). Do not port specs of out-of-scope behaviour to lift the numbers.
2. **Test titles are a contract** (D7). `@pytest.mark.describe` / `@pytest.mark.it` texts must be equal to the upstream `describe()` / `it()` titles, character for character.
3. **A `skip` means "out of scope", never "not fixed yet".** `specs_diff.py` collects with `-p no:skip`, so the `reason=` string is the only record of the gap. It must name the unsupported feature and why it is out of scope.
4. **Never edit generated files by hand**: `tests/REDNODES-SPECS-DIFF.md` (use `task specs`), `connectors/*.json`, `connectors/cases/` and the table of `docs/architecture/connectors-catalog.md` (use `task connectors`), and `Cargo.lock` (let `cargo` update it).
5. **Run `cargo fmt` before you commit.** Root `rustfmt.toml`: 120 columns, `use_small_heuristics = "Max"`.
6. **Keep clippy clean.** `cargo clippy -p pnex-flow-core --tests` is a fast local check.
7. **Commits**: English, present tense, imperative, subject of 72 characters maximum. Do not mix unrelated changes in one commit.
8. **Copy the existing style.** New nodes and runtime code follow the closest existing implementation.
9. **Add dependencies deliberately.** Workspace versions are in the root `Cargo.toml`. Node-specific crates go behind a `nodes_*` feature in `crates/core/Cargo.toml`. A new dependency must justify its memory and binary-size cost.
10. **Fail loudly on out-of-scope config** (D8). Return `PnexFlowError::NotSupported` or a node error, never a `log::warn!`, a silent no-op or a fabricated value. The fallback to the `unknown` node (`crates/core/src/runtime/flow.rs`) is a backstop, not a pattern.
11. **Upgrade with Node-RED** (D12). Move `3rd-party/node-red` to a release tag, then port the new and changed specs (`compatibility.md` §3.2).
12. **pnex-rust depends on this repository.** A change to a public API of `pnex-flow-core` or `pnex-flow-macro` must build in pnex-rust (`crates/pnex-node-*`). After a push to `main`, bump the submodule in pnex-rust.

## Docs: English ASD-STE100 + Mermaid (permanent rule, D11)

Same rules as pnex-geo. Every document in `docs/` follows ASD-STE100 Issue 9: about 80 % STE prose, 20 % usual dev form (tables, code blocks, routes, env vars).

- **One word = one meaning**: use the lexicon of `overview.md` §2. Never two names for one thing.
- **Short sentences**: 20 words maximum in a procedure, 25 in a description. Active voice, simple tenses. A requirement says "must", an option says "can". No semicolon.
- **Procedure**: one instruction per sentence, in the imperative. Condition first, then a comma.
- **Warning**: `**Danger:**` (data loss or leak, security), `**Caution:**` (failure, degraded service), then the instruction, then the risk.
- Identifiers, routes, types, env vars: in `code`, as written in the code.

A domain doc has these sections. Omit an empty one.

1. Summary
2. Concepts: terms and one diagram
3. Operation: diagrams and text
4. Requirements: numbered, each one can be checked
5. Decisions: Dn, title, one line
6. Interfaces
7. Remaining work

Mermaid: a diagram for each flow, life cycle or concept with more than two actors. Never ASCII art. 15 nodes maximum. `flowchart` header: `---` / `config:` / `  layout: elk` / `---`.

Change to an existing doc:
- A doc describes the **current state**. Delete old content: git keeps it. No "History" section.
- Keep each decision with its number Dn, its title and one line. A cancelled decision says what replaced it.
- Before you rename or move a doc or a heading, update all its references in the same commit.
- Do not make a choice that belongs to the user: put it in "Remaining work".

## Organisation of `docs/`

- `docs/architecture/`: one doc per domain (`overview`, `compatibility`, `performance`, `ui`, `palette`, `streaming`, `databases`, `connectors`, `ai`, `executions`, `packaging`, `licensing`, `roadmap`). Put a new topic in the doc of its domain first.
- Decisions Dn are global and never reused. Next free number: **D64**.
- `docs/journal/`: dated records (`YYYY-MM-DD-topic.md`): audits, decisions, benchmarks, field tests. Do not rewrite them. Add new ones.
- `roadmap.md` says only what comes next.
- If a code change changes a behaviour in `docs/`, update the doc in the same commit.

## Orientation

| Path | Contents |
|---|---|
| `crates/core/src/runtime/engine/` | engine load/start/stop, redeploy, `run_once_with_inject` (test entry point) |
| `crates/core/src/runtime/flow.rs` | flows, node wiring, per-node `mpsc` channels, subflow ports |
| `crates/core/src/runtime/nodes/mod.rs` | `FlowNodeBehavior`, `with_uow`, `fan_out_one`/`fan_out_many` |
| `crates/core/src/runtime/nodes/<category>/` | node implementations by category |
| `crates/core/src/runtime/model/` | `Msg`, `MsgHandle`, `Variant`, `ElementId`, JSON deserialisers |
| `crates/core/src/runtime/context/` | context stores (memory, local fs) |
| `tests/__init__.py` | Python test helpers: `run_single_node_with_msgs_ntimes`, `run_flow_with_msgs_ntimes`, ... |
| `scripts/specs_diff.json` | registry that maps each ported node to its upstream spec file |

Runtime model: the engine owns flows. Each node is one tokio task with a bounded input channel and processes **one message at a time**, in order (D4). Messages are `Arc<RwLock<Msg>>` handles sent through per-port wire senders, which apply back-pressure. Nodes self-register through `#[flow_node]` and `inventory` (D5), so there is no central node list: only the `mod` declaration.

## Environment gotchas

- Submodules: `git submodule update --init --recursive`. The audit script also needs `node_modules` inside `3rd-party/node-red` (mocha).
- The pytest suite loads `target/<PNEX_FLOW_BUILD_TARGET>/<PNEX_FLOW_BUILD_PROFILE>/pnex_flow_pymod.*`. The two env vars must match your build (`PNEX_FLOW_BUILD_PROFILE` is `debug` by default, `ci` in CI). On Windows the loader copies the `.dll` to `.pyd`: **rebuild before you run the tests**.
- PyO3 needs Python 3.12 or 3.13. `uv sync` creates `.venv` with the version of `.python-version` (3.12, as in CI). `Taskfile.yaml` sets `PYO3_PYTHON` to `.venv/bin/python`. Without `task`, set `PYO3_PYTHON` yourself.
- `pytest.ini` sets `asyncio_mode = strict` (each async test needs `@pytest.mark.asyncio`) and a 5 s timeout per test.

## graphify

This project has a graphify knowledge graph in `graphify-out/` once it is built (`/graphify`). Use it first for questions about the architecture and the relations between files. Read `graphify-out/GRAPH_REPORT.md` for the overview.
