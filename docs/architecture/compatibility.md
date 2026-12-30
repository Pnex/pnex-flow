# Compatibility

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Node porting procedure | `.claude/skills/port-node-red-node/SKILL.md` |

## 1. Summary

This doc says how PNeX Flow stays compatible with Node-RED. The reference is Upstream: the Node-RED checkout `3rd-party/node-red`, at v5.0.12. Compatibility is conditional (D1). What we ship behaves like Upstream. What we do not ship fails with an error (D8). The Spec tests prove the first part (D7).

## 2. Concepts

- **Supported feature**: a Node, option or property type that PNeX Flow offers. It must behave like Upstream.
- **Out-of-scope feature**: a feature that we do not offer. Its cost in memory or binary size is too high, or it needs the Node.js ecosystem.
- **Skip**: a Spec test with `@pytest.mark.skip(reason=...)`. The reason names the Out-of-scope feature and why.
- **Coverage report**: the output of `scripts/specs_diff.py`. It compares the Upstream `it()` titles with the pytest titles.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    up[Upstream it] --> port{Supported?}
    port -->|yes| test[Spec test passes]
    port -->|no, but recognised| skip[Skip + NotSupported]
    port -->|no| absent[absent from report]
    test --> report[Coverage report]
    skip --> report
    absent --> report
```

## 3. Operation

### 3.1 Spec tests

1. Implement the Node in Rust.
2. Port the Upstream `it()` tests to pytest, with the same titles.
3. Register the pair in `scripts/specs_diff.json`.
4. Regenerate the Coverage report: `task specs`. It writes `tests/REDNODES-SPECS-DIFF.md`.

`specs_diff.py` collects with `-p no:skip`, so a Skip counts as covered. The `reason=` string is the only record of the gap. The Coverage report is an audit, not a target: 100 % is not a goal.

### 3.2 Upgrade to a new Node-RED release (D12)

```mermaid
---
config:
  layout: elk
---
flowchart LR
    bump[Move submodule to new tag] --> build[Build Editor]
    build --> diff[specs_diff.py]
    diff --> port[Port new and changed it]
    port --> fix[Fix the runtime]
    fix --> green[CI green]
```

The `-`/`+` pairs of the Coverage report show the changed titles.

### 3.3 Build features

| Feature | Content | Default |
|---|---|---|
| `nodes_file_encodings` | legacy text encodings of `encoding_rs` for the file nodes | yes |
| `file_encodings_legacy` | more single-byte code pages, tables generated from iconv-lite (MIT) by `scripts/generate_file_encodings.cjs` | in `full` |
| `nodes_serialport` | `serial in`, `serial out`, `serial request`, `serial control` | yes |
| `nodes_cbor` | `cbor` | yes |
| `nodes_kafka` | `kafka-broker`, `kafka in`, `kafka out` (`streaming.md`). The binary grows by 3.0 MB | in `full` |
| `nodes_nats` | `nats-server`, `nats in`, `nats out` (`streaming.md`). The binary grows by 1.2 MB | in `full` |
| `nodes_connectors` | Connectors and trigger Nodes for GitHub, Google Sheets, Notion, Slack and Telegram, and the Manifests of the user directory (`connectors.md`) | in `full` |
| `nodes_postgres` | `postgres-server`, `postgres` (`databases.md`). The binary grows by 1.0 MB | in `full` |
| `nodes_mysql` | `mysql-server`, `mysql` (`databases.md`). The binary grows by 0.9 MB | in `full` |
| `nodes_redis` | `redis-server`, `redis`, `redis in` (`databases.md`). The binary grows by 0.7 MB | in `full` |
| `nodes_mongodb` | `mongodb-server`, `mongodb` (`databases.md`). The binary grows by 4.6 MB | in `full` |
| `nodes_mail` | `smtp-server`, `mail out`, `imap-server`, `mail in` (`databases.md`). The binary grows by 1.2 MB | in `full` |
| `nodes_ai` | `ai-model`, `ai-mcp-server`, `ai chat`, `ai agent`, `ai tool`, `ai embedding` (`ai.md`). The binary grows by 0.7 MB | in `full` |
| `executions` | History of the Executions and its Admin API routes, which Node-RED does not have (`executions.md`). The binary grows by 0.7 MB | in `full` |

The Editor files of the serial and CBOR Plug-ins come from `3rd-party/node-red-nodes`. Those of the streaming Plug-in, of the database and mail Plug-in and of the AI Plug-in are in their `editor/` directory. Node.js is not necessary at runtime.

## 4. Requirements

1. A test title must be equal to its Upstream title.
2. A Skip must never apply to a Supported feature.
3. An Out-of-scope feature that the Editor can produce must fail at deploy or at runtime, with `PnexFlowError::NotSupported` or a Node error.
4. Do not edit `tests/REDNODES-SPECS-DIFF.md` by hand.

## 5. Decisions

- **D1 Embedded first, compatible where supported** (`overview.md`).
- **D7 Spec tests are the contract**.
- **D8 Fail loudly**.
- **D12 Upgrade with Upstream**.
- **D20 Telemetry as Upstream, off until the user chooses** (`overview.md`).
- **D24 A message is a tree of data values**: a message or context value cannot hold a circular reference or a JavaScript function. A function node that sends one gets the error `a circular reference cannot leave the JavaScript sandbox`.
- **D27 Inbound MQTT queue without a limit, as Upstream** (`overview.md`).
- **D28 The process environment stays out of the flows (SEC-3)** (`overview.md`).
- **D29 A slow Editor connection loses its oldest messages** (`overview.md`).
- **D65 A reproduced bug of Upstream is corrected before Upstream corrects it**: each one has a test and a line in `docs/journal/2026-12-30-upstream-issues.md`. At each upgrade (§3.2), compare them with the correction of Upstream.

## 6. Interfaces

Known Out-of-scope features:

| Feature | Behaviour |
|---|---|
| Login with a Passport.js strategy (`adminAuth.type = "strategy"`) and the JavaScript functions of `adminAuth` | `NotSupported` at start. `POST /auth/token` with a `code` gives HTTP 400, `Invalid exchange code` |
| Palette install, remove (`POST /nodes`, `DELETE /nodes/{module}`) | HTTP 400 (`palette.md`) |
| Node-RED plugins and theme plugins (Node.js modules) | `GET /plugins` gives an empty list |
| Library sources of `editorTheme.library.sources` (plugins of type `node-red-library-source`) | only the `local` and `examples` libraries |
| Sessions that several Editors share (`editorTheme.multiplayer.enabled = true`) | `NotSupported` at start |
| `httpAdminCors.origin` as a JavaScript function or a regular expression | the `[web]` table is TOML: a string, a boolean or a list |
| `web.https` options other than `key` and `cert` (`pfx`, `passphrase`, `ca`), an `https` function | `NotSupported` at start |
| Serial CTS/DSR output control | configuration error at deploy |
| External modules of the `function` node (`libs`) | deploy error, as upstream with `functionExternalModules: false` |
| Node modules written in JavaScript (`RED.nodes.registerType`) | no loader. Node types are Rust and register at build time (D5). A package of `<userDir>/node_modules` with a JavaScript Node is not loaded, the log says it. Subflow modules load (D23, `palette.md`) |
| `$moment` in JSONata | expression error |
| A partial (`{{>name}}`) in a `template` node | node error `NotSupported`. Upstream also fails, with `tokens.forEach is not a function` |
| `httpNodeMiddleware` (an express middleware function) | `NotSupported` at start |
| A regular expression in the URL of an `http in` Node (`/a/:id(\d+)`) | `NotSupported` at deploy |
| A `logging` logger with a JavaScript `handler` | `NotSupported` when the Engine loads |
| The multi-label public suffixes (`co.uk`, `github.io`) in the cookie jar of `http request` (D26) | the jar keeps a cookie with such a `Domain` for the redirects of one message. A top-level label or an IPv4 address is refused, as Upstream |
| TLS keys and PKCS#12 files encrypted with RC2 or RC4 (AES and 3DES only) | `NotSupported` at the connection. Node.js 18 and later also refuse RC2 and RC4 |
| MQTT v5 properties (`userProperties`, `sessionExpiry`, `topicAliasMaximum`, the `properties` of `birth`, `close`, `will`) in the `msg.broker` of a `connect` action | node error `NotSupported`. The other broker options apply, as Upstream `setOptions` |

Deploy: `POST /flows` reads the `Node-RED-Deployment-Type` header (`full`, `flows`, `nodes`, `reload`). `Engine::deploy_flows` compares the new configuration with the running one (`flows_util::diff_configs`). A `nodes` deploy restarts the changed and removed nodes. A `flows` deploy also restarts the linked and rewired nodes. The other nodes keep running and get their new wires. Another value gives HTTP 400.

Config nodes of a flow (a config node with a `z`): the flow builds them before its other nodes, in the order of the flows JSON. A config node that refers to another config node of the flow is built after it. A loop of references gives the deploy error `Circular config node dependency detected`. The flow stops its config nodes after its other nodes. `${NAME}` in a config node of a flow reads the environment of the flow.

Missing node types: when the flows use a node type that the registry does not have, the engine does not start. It logs `Waiting for missing types to be registered:` and each type, and the editor gets the `runtime-state` notification with the error `missing-types`. A partial deploy needs a configuration without missing types. An embedder that leaves node types out on purpose can set `runtime.engine.missing_types = "placeholder"`. Then each node of a missing type runs as the inert `unknown` node, the flows start, and the engine logs each missing type as a warning. The default is `"wait"`, the upstream behaviour.

Flow ids: a deploy or a load refuses a configuration that uses `__proto__`, `constructor` or `prototype` as an id, a type, a wire or a link. The error code is `invalid_flow_id` (HTTP 400).

Credentials in the Admin API: `GET /flow/{id}` does not give the values of the `cred` environment variables or the credentials of a Node. `GET /credentials/{type}/{id}` gives an empty object when the type is not the one of the deployed Node.

Subflows without an instance: Node-RED accepts a subflow that has no instance. The subflow is a template and nothing in it runs. The subflows that only this subflow uses do not run either.

Flows module: `runtime::flows_module::FlowsModule` is the upstream `flows/index.js`. It reads the flows from a `FlowStorage` (`load`), saves the deployed flows without their credentials (`set_flows`), and owns the engine. It also gives `each_node`, `check_type_in_use` (error code `type_in_use`) and `add_flow`.

Flow settings: `runtime.flow.node_close_timeout` is the Node-RED `nodeCloseTimeout`, in milliseconds (default 15000). A stop waits this long for each node. A node that closes later reports `Error stopping node: Close timed out`. An error that a node raises again on the message of its own error stops at the tenth catch, with the warning `Message exceeded maximum number of catches`.

Environment variables of type `cred` read the credentials of their owner. The owner is the `global-config` node (`credentials.map`), the tab, the group or the subflow (instance first, then template).

An environment variable of type `conf-type` with the value `${NAME}` reads the setting `NAME` of its parent: the id of a config node. Another `conf-type` value is a string. A property of a Subflow module with `ui.type = "conf-types"` works the same way (`palette.md`).

Context settings: `runtime.context` is the Node-RED `contextStorage` (`default`, `stores.<name>.provider`). The top-level keys `functionGlobalContext` and `exportGlobalContextKeys` have the Node-RED meaning.

Admin API settings: the `[web]` table holds the Node-RED settings of the Admin API, with their Node-RED names. The server reads `httpAdminRoot` (`false` removes the Admin API), `httpNodeRoot`, `httpNodeCors` (`overview.md` §3.9), `disableEditor`, `httpAdminCors`, `apiMaxLength`, `webSocketKeepAliveTime`, `diagnostics`, `runtimeState`, `editorTheme`, `paletteCategories`, `readOnly`, `flowFilePretty`, `externalModules`, `nodeDefaults`, `httpStatic` and `httpStaticRoot`. The security settings (`adminAuth`, `httpNodeAuth`, `httpStaticAuth`, `https`, `requireHttps`) are in `overview.md` §3.7. `editorTheme` is the Upstream theme (`editor/theme.js`). `editorTheme.codeEditor.lib` can be `monaco`, `ace` or `basic` (other values give `basic`). `editorTheme.schemes` can hold `light` and `dark`: both by default.

Admin API files in the user directory, as Upstream: `.config.nodes.json` (Node set states, `palette.md`), `.config.users.json` (the settings of each Editor user) and `lib/<type>/` (the `local` library). `.sessions.json` holds the sessions of `adminAuth`. A library path that leaves `lib/<type>/` gives HTTP 403.

Runtime settings (`crates/core/src/runtime/settings.rs`), as Upstream `runtime/lib/settings.js`:

1. The local settings come from the configuration. They are read-only: a change gives `Property '<name>' is read-only`.
2. The global settings are in the user directory, in the Upstream files `.config.runtime.json`, `.config.nodes.json`, `.config.users.json`, `.config.projects.json` and `.config.modules.json`. A change writes only the file of the changed section.
3. A Node type declares its Editor settings with `inventory::submit!(NodeSettingsDefinition { .. })`. Each name must start with the Node type in camel case. `GET /settings` gives the exportable settings of the enabled Node sets.
4. At its first start, the server writes an `instanceId` of 16 hex digits.

Telemetry (`crates/core/src/runtime/telemetry.rs`, D20): the update check of Upstream. It is off until the user makes a choice in the Editor (`telemetryEnabled` in the user settings). `telemetry.enabled` in the configuration gives the default. With `telemetry.enabled = false` and `telemetry.locked = true`, the Editor cannot start it. When it is on, the server sends one report each day to `https://telemetry.nodered.org/ping`. A newer release gives the retained notification `notification/update-available`. The report has `env.pnex-flow` in place of `env.nodejs`.

Diagnostics: `GET /diagnostics` gives the Upstream report. The `nodejs` part tells the PNeX Flow version and the memory of the process. `runtime.settings` gives `SET` or `UNSET` for the secret settings, and only the module of each context store.

Start and stop:

1. At start, a module of `.config.nodes.json` that the binary does not have is a missing module. The server logs `Missing node modules:`, then removes the module from the file.
2. When a logger reports metrics, the server logs `runtime.memory.rss`, `runtime.memory.heapTotal` and `runtime.memory.heapUsed` each `runtimeMetricInterval` milliseconds (default 15000).
3. On Unix, `SIGTERM` stops the flows and closes the context stores, as `Ctrl+C` does.

Comms: a blank status of a Node goes to the Editor only when it replaces a retained status. A status gives only `text`, `fill` and `shape`.

Admin API deploy: `POST /flows` with `Node-RED-API-Version: v2` and a `rev` that is not the current revision gives HTTP 409, `version_mismatch`. One deploy runs at a time. An error gives HTTP 400 with `{code, message}`. A deploy continues to its end when the client disconnects. During a merge of the active Project, a deploy gives `git_merge_conflict` and the flows do not change.

Files of a deploy: the server first copies the old `flows.json` and `flows_cred.json` to `.flows.json.backup` and `.flows_cred.json.backup`. The JSON is indented with 4 spaces, unless `flowFilePretty = false`. With `readOnly = true`, a deploy writes no file. A `reload` deploy reads the flows and the Credentials from their files. It writes no file.

A Node that cannot be built: at the start of the runtime, the engine logs the error of the Node and starts the other Nodes, as Upstream. A deploy gives the error and restores the previous flows. `Engine::with_json` gives the error to the embedder.

The Spec tests of the Admin API are in `tests/editor_api/`. Each test starts the `pnex-flow` binary with a new user directory. Then it sends HTTP and websocket requests (`tests/editor_api/__init__.py`).

The Spec tests of the Editor client (`tests/editor_client/`) run the Upstream mocha specs in Node.js, as Upstream does. First each test makes sure that the server serves the tested module in `red/red.js`. They need the `node_modules` of `3rd-party/node-red` (`task setup`).

`pnex_flow_core::utils::exec::run` is the Upstream `RED.util.exec`. It runs a command and gives `{code, stdout, stderr}`. It can send each output chunk to a receiver of `event-log` events.

The Python test bridge encodes a binary value as `{"$__el_type":"Buffer","data":[...]}` (`tests/PYTHON-BUFFER-BRIDGE.md`).

## 7. Remaining work

- Serial Nodes: test them on a real device. This is a manual test, because CI has no serial device.
  1. Connect a serial device, or two USB serial adapters with a null-modem cable.
  2. Deploy a flow with `serial in`, `serial out` and `serial request` on the port.
  3. Make sure that the messages go out and come back with the configured delimiter and timeout.
