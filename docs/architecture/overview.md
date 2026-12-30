# Overview

| Topic | Doc |
|---|---|
| Domains | `compatibility.md`, `performance.md`, `ui.md`, `palette.md`, `streaming.md`, `databases.md`, `connectors.md`, `connectors-catalog.md`, `ai.md`, `executions.md`, `packaging.md`, `licensing.md` |
| Next steps | `roadmap.md` |
| Fork and rename | `docs/journal/2026-12-10-hard-fork.md` |
| Audit | `docs/journal/2026-12-10-audit.md` |

## 1. Summary

PNeX Flow is a flow runtime in Rust. It executes the Node-RED `flows.json` format, and the Node-RED editor is in the binary. The target is embedded and edge hardware with a small memory budget (D1). PNeX Flow is a hard fork of EdgeLinkd. It follows Node-RED upstream, not EdgeLinkd (D2). It is also the flow engine of pnex-rust, which vendors it as a git submodule.

## 2. Concepts

This section is the project lexicon. All the docs use these words with these meanings only.

- **Flow**: one tab of the editor, with its Nodes and Wires. A `flows.json` file holds all the Flows.
- **Node**: one processing unit of a Flow. In the runtime, one Node is one tokio task.
- **Wire**: a link from one output port of a Node to the input of another Node.
- **Msg**: the message that goes along a Wire (`Msg`, shared as `MsgHandle`).
- **Subflow**: a Flow that the editor uses as one Node.
- **Engine**: the runtime object that loads, starts, stops and redeploys the Flows.
- **Context**: the key-value store of a Node, a Flow or the global scope.
- **Credentials**: the secret properties of a Node (user, password, key). They are not in `flows.json`. They are in `flows_cred.json`, encrypted.
- **Editor**: the Node-RED web editor (`3rd-party/node-red`), served by the binary.
- **Admin API**: the HTTP API that the Editor uses (`crates/web`).
- **Upstream**: the pinned Node-RED checkout `3rd-party/node-red`. It is the behaviour reference.
- **Spec test**: one upstream mocha `it()` test, ported to pytest in `tests/`.
- **Plug-in**: a Node crate in `node-plugins/`, linked at build time.
- **Connector**: the Nodes of one online service, described by a Manifest (`connectors.md`).
- **Trigger**: a source of Events in an online service, by Webhook or by Poll (`connectors.md` §3.6).
- **Execution**: all that one start Msg causes in the Flows (`executions.md`).
- **Node set**: a group of Node types of one module, `<module>/<set>`. The Admin API enables and disables Node sets (`palette.md`).
- **Module list**: the modules of the Registry with their Node sets, as Upstream `registry.js` (`TypeRegistry`, `palette.md`).
- **Subflow module**: a package whose Node is a Subflow in a JSON file (`palette.md`).
- **Hook**: a handler that the runtime calls at one point of the Msg path, as Upstream `RED.hooks` (`crates/core/src/runtime/hooks.rs`).
- **Storage**: the files of the user directory that keep the Flows, the Credentials, the settings, the sessions and the library, as Upstream `localfilesystem` (`crates/core/src/runtime/storage/`).
- **Project**: a git repository in `<userDir>/projects/<name>` that holds the Flows file and the Credentials file. When a Project is active, the Flows come from it.
- **Desktop application**: the App as a native program, which starts its own runtime (`packaging.md`).
- **Node-RED log**: the log of the Nodes and of the Engine, filtered by the `logging` settings, as Upstream `@node-red/util/lib/log.js` (`crates/core/src/runtime/red_log.rs`).

```mermaid
---
config:
  layout: elk
---
flowchart LR
    editor[Editor] -->|deploy| admin[Admin API]
    admin --> engine[Engine]
    file[flows.json] --> engine
    cred[flows_cred.json] --> engine
    engine --> flow[Flow]
    flow --> node[Node]
    node -->|Msg on Wire| node2[Node]
    node --> ctx[Context]
    upstream[Upstream] -.->|spec tests| node
```

## 3. Operation

### 3.1 Components

| Path | Component |
|---|---|
| `src/` | the `pnex-flow` binary: `run`, `list`, Editor or headless |
| `crates/core/` | the runtime: Engine, Flows, Nodes, Context, Msg, JavaScript bridge |
| `crates/web/` | Admin API and Editor server (axum) |
| `crates/macro/` | `#[flow_node]` and `#[global_node]`: Node self-registration |
| `crates/pymod/` | `pnex_flow_pymod`: the Python extension that the Spec tests use |
| `ui/` | the App: Dioxus 0.8, for the web and the desktop, separate workspace (`ui.md`, `packaging.md`) |
| `node-plugins/` | Plug-ins: serial port, CBOR, Kafka and NATS (`streaming.md`), databases and mail (`databases.md`), AI (`ai.md`) |
| `tests/` | the Spec tests (pytest) |
| `3rd-party/node-red` | Upstream, git submodule, v5.0.12 |

### 3.2 Message path

```mermaid
sequenceDiagram
    participant A as Node A task
    participant W as Wire (bounded channel)
    participant B as Node B task
    A->>W: send MsgHandle
    Note over W: full channel = back-pressure on A
    W->>B: receive
    B->>B: process one Msg
    B->>W: send to its output Wires
```

Each Node is one tokio task with a bounded input channel. A Node processes one Msg at a time, in order, as Node-RED does (D4). A Msg is an `Arc<RwLock<Msg>>`. The output port of a Node clones the handle for each Wire. The clones of a Msg share their objects until one side changes them.

A Msg is a tree of `Variant` values (D24). Next to the JSON values, a `Variant` can be a `Date`, a `RegExp`, a Buffer (`Bytes`), a number that is not finite (`NonFinite`: `NaN`, `Infinity`, `-Infinity`) or a JavaScript `Error` (`Error`: `name`, `message`, `stack`). JSON gives `null` for `NonFinite` and `{}` for `Error`, as `JSON.stringify` does. The debug sidebar shows them as Node-RED does.

When a Node fails on a Msg (upstream `done(err)`), the Flow gives the error to its `catch` Nodes. When no `catch` Node handles it, the Node writes it to the Node-RED log at the `error` level. A Node of the flows JSON without `z` is in the flow `global`, as in the Node-RED test helper.

A `file` Node that stops writes the Msgs of its queue first, as the upstream `close` does.

### 3.3 Node registration

A Node type registers itself with the `#[flow_node]` macro and `inventory` (D5). There is no central list of Nodes: the `mod` declaration is sufficient. There is no dynamic loader. A Plug-in is a crate behind a cargo feature.

### 3.4 Credentials

The Engine keeps the Credentials of each Node in a store, as Upstream `runtime/lib/nodes/credentials.js` does (`crates/core/src/runtime/credentials.rs`).

```mermaid
sequenceDiagram
    participant E as Editor
    participant A as Admin API
    participant G as Engine
    participant F as Files
    E->>A: POST /flows (Nodes with credentials)
    A->>G: redeploy
    G->>G: extract credentials, merge with the store
    G->>G: give each Node its credentials
    A->>F: flows.json without credentials
    A->>F: flows_cred.json, encrypted
    E->>A: GET /credentials/:type/:id
    A-->>E: text values, has_<name> for passwords
```

1. At deploy, the Engine takes the `credentials` property out of each Node. The password `__PWRD__` keeps the saved value. An empty value deletes it.
2. The Node builder reads its Credentials in `config.rest["credentials"]`.
3. `flows_cred.json` is encrypted with AES-256-CTR, in the Upstream format. A file from Node-RED loads in PNeX Flow.
4. The key is the SHA-256 of `credentialSecret` from the configuration. Without it, the Engine makes a key one time and keeps it as `_credentialSecret` in `<home_dir>/.config.runtime.json`. `credentialSecret = false` turns off the encryption.
5. A Node type declares its credential fields with `inventory::submit!(CredentialsDefinition { .. })`, next to its Node.

**Danger:** Keep `.config.runtime.json` with `flows_cred.json`. Without the generated key, the Credentials cannot be decrypted and are lost.

### 3.5 Node-RED log

The Nodes and the Engine write their messages to the Node-RED log (D17). Rust internals write to the `log` crate only.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    node[Node: log, warn, error] --> redlog[Node-RED log]
    engine[Engine: start, stop] --> redlog
    redlog -->|logging.console filter| console[Console logger]
    redlog --> handler[Rust handlers]
    console -->|target node-red| logcrate[log crate]
    logcrate --> host[log4rs or the pnex-rust logger]
```

1. The Engine reads the `logging` settings when it loads. `console` is the console logger, with `level` (`off`, `fatal`, `error`, `warn`, `info`, `debug`, `trace`, `audit`, `metric`), `metrics` and `audit`. An unknown level is `info`.
2. A logger other than `console` needs a `handler`. Upstream gives a JavaScript function. PNeX Flow fails with `NotSupported` for a `handler`, and ignores a logger without one, as Upstream.
3. The console logger formats the Upstream line, for example `11 Dec 14:30:00 - [info] [function:name] text`. It writes the line to the `log` crate with the target `node-red`.
4. The `pnex-flow` binary prints the target `node-red` as it is, on stderr. `--verbose 0` stops it. A `log_path` file of log4rs must let the target through.
5. When a logger reports metrics, each Node logs `node.<type>.receive`, `node.<type>.send` and `node.<type>.done`.
6. The Editor settings do not contain `logging`, as in Upstream.

### 3.6 Hooks

A program that embeds PNeX Flow adds Hooks with `hooks::add(id, handler)` (D18). A Hook can read and change the Msg, halt it or fail.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    send[Node sends] --> onSend
    onSend --> preRoute
    preRoute -->|clone| preDeliver
    preDeliver --> postDeliver
    postDeliver -->|Wire| onReceive
    onReceive --> input[Node handles the Msg]
    input --> postReceive
    input -->|done| onComplete
```

1. The ids are the Upstream ids: `onSend`, `preRoute`, `preDeliver`, `postDeliver`, `onReceive`, `postReceive`, `onComplete`, and the module install ids. The runtime never triggers the module install ids, because PNeX Flow does not install modules.
2. An id can have a label: `onSend.audit`. `hooks::remove("*.audit")` removes all the Hooks of the label. `hooks::remove` needs a label.
3. The Hooks of one id run in the order of `add`. A handler returns `HookFlow::Halt` to stop the Msg, or an error. The runtime reports the error as an error of the Node: the sending Node for the send ids, the receiving Node for the other ids.
4. `postDeliver` runs before the receiving Node gets the Msg, as Upstream delivers on the next tick. It cannot stop the Msg.
5. Without a Hook for an id, the runtime reads one atomic value at that point. It builds no event.

**Caution:** The registry is global to the process. A Hook sees the Msgs of all the Engines of the process.

### 3.7 Security of the web server

The web server applies the Upstream security settings of the `[web]` table (D19). Without these settings, the server is open, as Upstream.

| Setting | Effect |
|---|---|
| `adminAuth` | Login with the OAuth2 password grant (`POST /auth/token`), bearer tokens on the Admin API, a permission for each route (`crates/web/src/auth.rs`) |
| `httpNodeAuth`, `httpAuth` | Basic authentication on the Node routes (§3.9) |
| `httpStaticAuth` | Basic authentication on the `httpStatic` files |
| `httpAdminAuth` | Basic authentication on the Admin API (deprecated Upstream) |
| `https` | TLS with `key` and `cert` (PEM text), on `rustls` |
| `requireHttps` | A request that is not secure goes to `https://` (HTTP 302). `X-Forwarded-Proto` tells the protocol behind a proxy |

```mermaid
sequenceDiagram
    participant E as Editor
    participant A as Admin API
    participant S as .sessions.json
    E->>A: GET /auth/login
    A-->>E: type credentials, prompts
    E->>A: POST /auth/token (username, password)
    A->>A: bcrypt check, scope check
    A->>S: save the session
    A-->>E: access_token, expires_in
    E->>A: request with Authorization Bearer
    A->>A: token, user, permission of the route
    E->>A: websocket /comms, auth packet
    A-->>E: auth ok
```

1. `adminAuth.type` can be `credentials`. Each user has a `username`, a bcrypt `password` and `permissions` (`*`, `read`, `write`, `<area>.read`, `<area>.write` or a list). `default.permissions` gives the permissions of the anonymous user. `adminAuth.tokens` is a list of API tokens (`token`, `user`, `scope`).
2. A session lives `sessionExpiryTime` seconds (default 604800). The server keeps the sessions in `<home_dir>/.sessions.json`, with the Upstream format, and removes a session 5 seconds after its expiry. With `readOnly = true`, it keeps them in memory only. A websocket connection with an expired or revoked session gets `{"auth":"fail"}` and closes.
3. The server counts the logins of 10 minutes. After 5 logins for one user from one address, or 50 for one user from all addresses, a login gives HTTP 429, `Too many login attempts`. A successful login resets the counter of its address. Behind a proxy, all clients have the address of the proxy.
4. A route without the permission gives HTTP 401 with an empty body. A request without a valid user gives HTTP 401 `Unauthorized` and a `WWW-Authenticate: Bearer` challenge.
5. The server makes each access token from 128 bytes of a CSPRNG. It compares tokens and basic passwords in constant time. It never logs a password or a token.
6. A basic `pass` is a bcrypt hash, or the MD5 hex digest of the password (32 characters, the legacy Upstream form).

7. The server refuses a request that changes the runtime, and a `/comms` connection, when the `Origin` header is not the host of the request (HTTP 403). This applies with and without `adminAuth`. The host is the one of `Host`, `X-Forwarded-Host` or `Forwarded`. `httpAdminCors.origin` permits other origins: a string, a list, or `true` for all. A request without `Origin` does not come from a browser page, and the server accepts it.
8. A `POST /nodes` with a `multipart/form-data` body must have the `Node-RED-API-Version` header.

**Danger:** `.sessions.json` holds the access tokens, and the Flow files can hold secrets. On Unix the server makes each file that it writes readable by its owner only (mode `0600`). Do not copy `.sessions.json` to another system.

**Caution:** If a proxy changes `Host`, make it send `X-Forwarded-Host`. Without this header, the Editor cannot deploy.

**Caution:** Do not use a setting that needs JavaScript. It stops the start with `NotSupported`. These settings are:

- `adminAuth.type = "strategy"` (a Passport.js strategy).
- A `users`, `authenticate`, `default` or `tokens` function, `tokenHeader`, and `adminAuth.module` as a module name.
- An array of middleware in `httpNodeAuth`, `httpNodeMiddleware`, and the `middleware` and `options` of `httpStatic`.
- An `https` option other than `key` and `cert` (`pfx`, `passphrase`, `ca`).

### 3.8 Storage and Projects

The Storage writes each file in the same way: it copies the old file to `.<name>.backup`, writes `<name>.$$$`, calls `fsync`, then renames the temporary file. An empty Flows file gets the content of its backup.

| Data | File |
|---|---|
| Flows | `flowFile`, else `flows_<hostname>.json`, or the Flows file of the active Project |
| Credentials | `<flows>_cred.json` beside the Flows file |
| Global settings | `.config.nodes.json`, `.config.users.json`, `.config.projects.json`, `.config.runtime.json` |
| Sessions | `.sessions.json` |
| Library | `lib/<type>/` |
| Position and waiting Events of a trigger Node | `connectors-state/<node id>.json`, without a backup (`connectors.md` §3.6) |
| History of the Executions, off by default | `executions/executions.jsonl` and `executions.1.jsonl`, without a backup (`executions.md` §3.2) |

The Storage moves an old `.config.json` to the four settings files. It keeps the old file. Only the setting `storageModule = "localfilesystem"` is valid. A module object needs Node.js.

`editorTheme.projects.enabled = true` enables the Projects. The Admin API then serves `/projects` and `/settings/user/keys`. Without the `git` program, or with git 1.x, the runtime logs a warning and disables the Projects, as Upstream.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    editor[Editor] -->|/projects| admin[Admin API]
    admin --> projects[Projects]
    projects -->|argument vector| git[git]
    projects -->|argument vector| keygen[ssh-keygen]
    git -->|GIT_ASKPASS| askpass[pnex-flow askpass]
    askpass -->|Unix socket| server[Response server]
    server --> projects
    projects -->|reload| engine[Engine]
    projects --> dir["userDir/projects/name"]
```

1. The runtime runs `git` and `ssh-keygen` with an argument vector, never through a shell. It checks each name, branch, URL and path as Upstream does, before the program runs.
2. A path must stay in `<userDir>/projects/<name>`. A path into a `.git` directory is refused.
3. The askpass program of git is the `pnex-flow` binary. With `PNEX_FLOW_GIT_SOCK_PATH` set, it sends the prompt to a Unix socket in a private directory (mode `0700`) and prints the answer.
4. The user names and the passwords of the remotes stay in memory. The runtime never logs them.
5. The private keys are in `<userDir>/projects/.sshkeys/<user>_<name>`, with the mode `0600`.

**Caution:** On Windows, the response server is not available. A remote that needs a password or a key passphrase fails there.

### 3.9 Node routes

The Node routes are the routes of the `http in` Nodes and the paths of the `websocket-listener` Nodes (Upstream `RED.httpNode`), and the Webhooks of the trigger Nodes (`connectors.md` §3.6). The server of the Editor serves them, on the same address as the Admin API, under `httpNodeRoot` (D25). The Engine keeps the routes (`Engine::http_node_routes`). `crates/core/src/runtime/http_node.rs` holds the Node app: `httpNodeAuth`, `httpNodeCors`, the route match and the websocket upgrade.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    client[HTTP client] --> server[Server, uiHost:uiPort]
    server -->|websocket upgrade of a listener path| ws[websocket-listener]
    server --> admin[Admin API, httpAdminRoot]
    admin -->|404 or 405| nodeapp[Node app, httpNodeRoot]
    nodeapp -->|no route| statics[httpStatic]
    nodeapp --> httpin[http in Node]
    httpin -->|Msg| flow[Flow]
    flow --> httpout[http response Node]
    httpout -->|response| httpin
```

1. The server gives each request to the Admin API first. A `404` or a `405` of the Admin API gives the request to the Node app, then to the `httpStatic` files, as express does.
2. `httpNodeRoot` is `/` by default (`httpRoot` when it is set). `httpNodeRoot = false` removes the Node routes: an `http in` Node then logs `Cannot create http-in node when httpNodeRoot set to false`.
3. `httpNodeAuth` (or `httpAuth`) applies to each path under `httpNodeRoot`, except `OPTIONS`. A websocket upgrade does not pass through it, as Upstream.
4. `httpNodeCors` answers each `OPTIONS` request under `httpNodeRoot` and adds the CORS headers to the answers of the routes, as the npm `cors` package.
5. A route path is an express 4 path: `:name`, `:name?` and `*`. A regular expression in the path gives `NotSupported` at deploy.
6. The body parsers are the Upstream ones. JSON (`strict`) and URL-encoded bodies stop at `apiMaxLength`. `multipart/form-data` needs `upload`. Other bodies are text or a Buffer, after the content type. `skipBodyParsing` gives a Buffer.
7. A request waits for its `http response` Node without a time limit, as Upstream. The session ends when the client closes the connection or the Flow stops.
8. `run --headless` starts the server without the Admin API and the Editor. The server then has only the Node routes and the `httpStatic` files. It does not start when `httpNodeRoot` is `false` and `httpStatic` is not set.

An embedder without `pnex-flow-web` can serve the Node routes. It must ask for it: `HttpNodeApp::from_config(cfg)` gives the Node app, then `HttpNodeApp::serve(listener, engine, cancel)` serves it on plain HTTP. `HttpNodeApp::handle` puts the Node app in the router of the embedder. Without this call, the Engine serves nothing.

**Caution:** Do not set `httpNodeMiddleware`. It is a JavaScript function, so the start fails with `NotSupported`. The old `port` and `host` options of the `http in` Node are not Node-RED options: they give `NotSupported` at deploy.

## 4. Requirements

1. Each Node, option and property type that PNeX Flow offers must behave like Upstream.
2. A configuration that PNeX Flow does not support must fail with an error, at deploy or at runtime.
3. Each supported Node must have its Spec tests.
4. A new dependency must be behind a cargo feature, so that a minimal build can remove it. Exceptions: `aws-lc-rs`, for the Credentials (D15), and `bcrypt` and `md-5`, for the authentication (D19).

## 5. Decisions

- **D1 Embedded first, compatible where supported**: we ship what fits the budget of edge hardware. What we ship behaves like Node-RED. What does not fit, we do not offer.
- **D2 Hard fork of EdgeLinkd**: we follow Node-RED upstream, not EdgeLinkd. We do not merge `oldrev/edgelinkd` and we do not send changes to it. The default branch is `main`.
- **D3 Name PNeX Flow**: the product name does not contain "Node-RED". We say "compatible with Node-RED", as the OpenJS trademark policy permits (`licensing.md`).
- **D4 One task per Node, one Msg at a time**: bounded channels give back-pressure. Order of messages is the Node-RED order.
- **D5 Static Node registration**: `#[flow_node]` and `inventory`. No dynamic loader, no npm palette install (`palette.md`).
- **D6 JavaScript only in the `function` node**: QuickJS. All other Nodes are native Rust.
- **D7 Spec tests are the contract**: test titles are the Upstream `describe()` and `it()` titles, character for character (`compatibility.md`).
- **D8 Fail loudly**: an unsupported configuration returns `PnexFlowError::NotSupported` or a Node error. Never a warning, a silent no-op or a fabricated value.
- **D9 Node-RED Editor for flow design**: replaced by D35.
- **D10 Dioxus App in the pnex-rust style**: the application UI is a Dioxus 0.8 web App in `ui/` (`ui.md`).
- **D11 Docs in English, ASD-STE100 and Mermaid**: same rules as pnex-geo (`CLAUDE.md`).
- **D12 Upgrade with Upstream**: we move `3rd-party/node-red` to each Node-RED release, then port the new Spec tests (`compatibility.md`).

- **D13 The App copies the pnex-rust Primitives**: a dependency on pnex-rust is circular (`ui.md`).
- **D14 Two paths, one address**: the App at `/app`, the Editor and the Admin API at the root (`ui.md`).

- **D15 Credentials as Upstream, crypto of pnex-rust**: `flows_cred.json` in the Upstream format (AES-256-CTR). The cipher comes from `aws-lc-rs`, the crypto library of pnex-rust. It is in all builds.

- **D16 HTTP client of our own for `http request`**: a HTTP/1.1 client on `httparse` and `rustls` replaces `reqwest`. It keeps the header case of the user and rejects bare LF line ends, as Node.js does. `reqwest` cannot do these two things.

- **D17 One Node-RED log, through the `log` crate**: the Node-RED log filters with the `logging` settings, then writes the Upstream line to the `log` crate (target `node-red`). The host prints it once. The stdout of pnex-rust stays free for its events.

- **D18 Hooks in Rust, one registry for the process**: `RED.hooks` as Upstream, with Rust handlers and a registry global to the process. PNeX Flow has no JavaScript settings file to add a Hook.

- **D19 Authentication as Upstream, in all builds**: `adminAuth`, `httpNodeAuth`, `httpStaticAuth` and `https` work as in Node-RED, with bcrypt passwords and the Upstream session file. The web server always has them, so `bcrypt` and `md-5` are in all builds.

- **D20 Telemetry as Upstream, off until the user chooses**: the update check of Node-RED, with the Upstream endpoint and opt-in. It needs the `nodes_http` feature for its HTTP client.

- **D21 Projects with the system `git` and `ssh-keygen`**: the Projects run the programs of the system, with the Upstream arguments, environment and error codes. No libgit2: the binary stays small, and a system without git disables the Projects at start.

- **D22 Module list as Upstream**: the Registry keeps its modules and Node sets as Upstream `registry.js`. The first Node set keeps a Node type, another one gets `type_already_registered`.
- **D23 Subflow modules from the user directory**: the Registry loads the JSON Subflow modules of `<userDir>/node_modules`. A package with a JavaScript Node is not loaded, and the log says it.

- **D24 A message is a tree of data values**: no circular reference, no JavaScript function in a message or a context value (`compatibility.md`).

- **D25 Node routes on the server of the Editor, a server of their own only on request**: the Node routes are under `httpNodeRoot`, as Upstream. These are the `http in` and websocket listener routes. They use the address of the Admin API. An embedder without `pnex-flow-web` calls `HttpNodeApp::serve` to serve them (§3.9).

- **D26 Public suffixes of cookies by rule `*` only**: the cookie jar of `http request` refuses a `Domain` that is a top-level label or an IPv4 address. The full public suffix list (`co.uk`, `github.io`) costs about 200 KB and needs updates, so it is out of scope. The jar lives for one message only.

- **D27 Inbound MQTT queue without a limit, as Upstream**: as MQTT.js, the `mqtt in` Node does not limit its queue. A limit needs back-pressure on the event loop of the shared broker connection. That stops the keep-alive of all the users of the broker.

- **D28 The process environment stays out of the flows (SEC-3)**: Upstream gives the environment variables of the process to the flows. PNeX Flow does not, because the host environment carries secrets of the platform. An embedder can give them with `RedEnvStoreBuilder::with_process_env`.

- **D29 A slow Editor connection loses its oldest messages**: Upstream keeps the messages for a slow `/comms` connection without a limit. PNeX Flow keeps 100 messages for each connection. When a connection lags, it skips the oldest messages, logs a warning and stays open. This keeps the memory bounded on an embedded device.
- **D30 One thread runs the Flows by default**: the `pnex-flow` binary uses one thread, and the scripts of the `function` nodes run on it. This uses the least CPU and memory. A busy script stops the other Nodes until its limit of 10 s. `--threads` or `runtime.threads` sets more threads, and each `function` node then has its own thread. An embedder of `pnex-flow-core` keeps one thread for each `function` node, unless it sets `runtime.flow.function_thread` to `false`.
- **D31 The release build optimises the speed**: `opt-level = 3`, not `"z"`. The binary grows from 17 MB to 26 MB, and the CPU cost of an HTTP request goes down by about 25 % (`performance.md`).
- **D32 QuickJS through the official `rquickjs` 0.12.2, without a JIT**: the `quickjs-jit` fork has a JIT. It was two times slower than its interpreter in our loop. Versions 0.13 and 0.14 crash when a time limit stops `array.find`. In version 0.15, a failed job stops the Node. `.cargo/config.toml` builds QuickJS with `-fno-semantic-interposition`. Without this flag, a long loop takes about 45 % more time. Cargo does not read this file in a submodule. Thus an embedder must set the flag in its own repository.

- **D33 Kafka and NATS Nodes of our own, in one Plug-in**: Node-RED has no core Node for them, so `streaming.md` is their contract. The clients are in pure Rust, without `librdkafka`: `krafka` for Kafka, because `rskafka` has no consumer groups, and `async-nats` for NATS. `krafka` is young and changes often, so we pin its exact version.

- **D34 `mimalloc` is the allocator of the binary on Linux**: with the allocator of glibc, JSON work costs about 50 % more CPU. Four threads then give little more than one. `mimalloc` also serves QuickJS. It adds 0.3 MB to the binary and 0.4 MB of memory at rest. The feature `no_thp` is necessary: huge pages add 12 MB to each process. To build without it, remove the Cargo feature `mimalloc`. An embedder of `pnex-flow-core` selects its own allocator.

- **D35 The App is the default flow editor**: `/` opens the App. The Editor stays at `/?editor`, as it comes with the Node-RED release. We do not extend it (`ui.md`).

- **D36 One Manifest for each service, one Executor for all**: a Manifest is JSON data without code, so D5 stays valid (`connectors.md`).

- **D37 The Catalog is optional**: the Connectors are behind a cargo feature and are not in the minimal build. This keeps D1.

- **D38 No Node.js, also not through a bridge**: the Engine loads a Node-RED `flows.json` without a change when all its Node types are supported. We port the useful `node-red-contrib-*` Nodes to Rust, or we write our own.

- **D39 One Node and one Account for each Connector**: a selection in the form gives the Operation (`connectors.md`).

- **D40 The Executor repeats only a request that the service refused**: HTTP 429, 403 with `Retry-After`, or 401 before a token refresh (`connectors.md`).

- **D41 Database and mail Nodes of our own, in one Plug-in**: Node-RED has no core Node for them, so `databases.md` is their contract. Each technology has its cargo feature, and none is in the default build (D1). The clients are in pure Rust on `rustls`: `tokio-postgres`, `mysql_async`, `redis`, `mongodb`, `lettre`, `async-imap` and `mail-parser`. We do not use `sqlx`: its pool and its macros have no use here.

- **D42 One connection for each Operation Node, and no second attempt**: a slow query of one Node does not stop another Node, and the order of the Msgs stays (D4). A Node does not know if the server did an operation that failed, so only the Flow can decide to send it again (`databases.md`).

- **D43 A Trigger gives an Event at least one time**: the Event is on the disk before the service gets its answer. After a normal restart no Event is lost and none comes two times. After a crash, the last ones can come again (`connectors.md`).

- **D44 A separate trigger Node for each Connector**: it has no input. If the API of the service permits it, the runtime makes the Webhook at the deploy and removes it with the Node (`connectors.md`).

- **D45 AI Nodes of our own, with two wire protocols and no SDK**: the protocols are OpenAI Chat Completions and Anthropic Messages. The Nodes use the HTTP client of the runtime. Many servers have the first one, also local ones. The Nodes are behind the cargo feature `nodes_ai`, not in the default build (D1). `ai.md` is their contract.

- **D46 A Tool is a Flow that ends at a `link out` Node**: an Agent calls it as a `link call` Node does. Thus all the Nodes and Connectors can be in a Tool without a change (`ai.md`).

- **D47 The Catalog is files outside the binary, and a tool makes them**: only the five first Connectors are in the binary (D1). The user installs another one with a copy of its Manifest. `scripts/connector_gen.py` makes the Manifest from a Selection and the official API specification, and refuses what is not in the specification (`connectors.md`).

- **D48 A host of the Account is one label, one option or one server**: an Account can give a part of a host. The deploy makes a fixed list of hosts from it, so the Credentials still go only to known hosts (`connectors.md` §3.4).

- **D49 An Execution follows the delivery token, never a property of a Msg**: a Flow sees no difference, and the Recorder belongs to one Engine. A Msg that a Node makes outside its unit of work starts another Execution (`executions.md`).

- **D50 The History is an append-only file, off by default, with the start Msg only**: two files of JSON lines that rotate. The cargo feature `executions` is not in the default build (D1). See `executions.md`.

- **D51 Connectors with code of our own**: new Rust code under the Apache License 2.0. The source is the public documentation of each service. No copy and no translation of code that is not under an open source license (`connectors.md`).

- **D52 A Manifest says when a service omits an empty list**: the property `omitsEmpty` of the pages (`connectors.md`).

- **D60 The Desktop application is the App with Dioxus desktop**: one UI crate serves the web and the desktop. pnex-rust does the same (`packaging.md`).

- **D61 The runtime of the Desktop application is a child process**: the program is the one of the command line. It stops with the Desktop application (`packaging.md`).

- **D62 One writer for a user directory with the Desktop application**: `run --stop-with-stdin` takes the user directory for itself (`packaging.md`).

- **D63 The Docker image is Debian slim with a user that is not root** (`packaging.md`).
- **D64 The Docker image is on Docker Hub, as `shanisma/pnex-flow`** (`packaging.md`).
- **D65 A reproduced bug of Upstream is corrected before Upstream corrects it** (`compatibility.md`).

Next free number: **D66**.

## 6. Remaining work

See `roadmap.md`.
