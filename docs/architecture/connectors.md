# Connectors

| Topic | Doc |
|---|---|
| Lexicon, Credentials, Hooks | `overview.md` §2, §3.4, §3.6 |
| Registry and Subflow modules | `palette.md` |
| Benchmark rules | `performance.md` §3.3 |

**Caution:** Do not use this doc as a user guide. The design is accepted, but no part of it is in the code.

## 1. Summary

PNeX Flow will offer more Nodes: online services, databases, triggers, AI and the history of executions. The code is new, in Rust, under the Apache License 2.0. The Node-RED contract does not change: same `flows.json`, same Editor, same Admin API routes, same Msg. A Flow that runs today must run in the same way after each lot.

## 2. Concepts

- **Connector**: the Nodes of one online service, for example Slack.
- **Manifest**: the JSON file that describes one Connector: its operations, fields, authentication and pagination. It contains no code.
- **Operation**: one action of a Connector, for example "send a message".
- **Executor**: the Rust code that runs the Operations of all the Manifests.
- **Catalog**: the set of Manifests that a user installs.
- **Account**: the configuration Node that holds the Credentials of a service.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    spec[Public API spec] --> gen[Generator]
    gen --> manifest[Manifest]
    manifest --> registry[Registry]
    registry -->|generated form| editor[Editor palette]
    registry --> executor[Executor]
    account[Account] --> executor
    flow[Flow] -->|Msg| executor
    executor -->|HTTPS| service[Online service]
    executor -->|Msg| flow
```

## 3. Operation

### 3.1 Functions to cover

These sizes are not exact.

| Family | Size | PNeX Flow |
|---|---|---|
| Services with an HTTP API | about 230 services | Manifests and one Executor |
| Databases, mail, files, message brokers | about 20 Connectors | Rust Nodes in Plug-ins. MQTT, Kafka, databases and mail exist |
| Local logic and data | about 50 functions | the Node-RED Nodes first, then new Nodes for what they do not do |
| AI: models, agents, memory, vector stores, MCP | about 120 Nodes | a Plug-in |
| Triggers | about 100 Nodes | webhook, polling and schedule in the Executor |
| History, retry, replay of an execution | one store | a Hook fills the store |

### 3.2 One Msg through a Connector

```mermaid
sequenceDiagram
    participant F as Flow
    participant E as Executor
    participant A as Account
    participant S as Online service
    F->>E: Msg
    E->>A: read the Credentials
    A-->>E: token, refreshed if it is expired
    E->>S: HTTPS request
    S-->>E: response
    E-->>F: Msg, result in msg.payload
```

1. One Msg makes one Operation. A list of results is an array in `msg.payload`. The `split` Node makes one Msg for each element.
2. A field of the form accepts the Node-RED property types: text, `msg`, `flow`, `global`, JSONata and environment variable.
3. The Executor keeps the other properties of the Msg.
4. If the service refuses the request, the Msg goes to the `catch` Nodes.
5. If the service answers HTTP 429, the Executor waits for the time in `Retry-After`, then tries again. The number of tries has a limit.

### 3.3 Palette and form

The Registry already makes the Editor definition of each Subflow module (`crates/core/src/runtime/registry/subflow.rs`). A Manifest uses the same method. The Editor gets a usual Node definition, so the user drags the Connector from the palette. The Editor files do not change.

The Registry loads the linked Node types from `&'static MetaNode`. A Manifest is not known at build time, so it needs its own load path, as Subflow modules have.

### 3.4 Origin of the content

1. Write each Manifest from the public documentation or the public API spec of the service.
2. Record the source URL and its license in the Manifest.
3. Do not copy or translate code, texts, tests or icons of a product without an open source license.
4. Do not show the source of such a product to the author of the code, person or AI agent.

**Danger:** Do not translate such code to Rust. A translation can be a derivative work, and the license of the original then applies to PNeX Flow.

### 3.5 Lots

| Lot | Content | Exit test |
|---|---|---|
| C1 | Manifest format, Executor, OAuth2, pagination, retry. Slack, GitHub, Telegram, Notion, Google Sheets | the five Connectors run from the Editor |
| C2 | PostgreSQL, MySQL, Redis, MongoDB, mail (`databases.md`, in the code) | tests against real servers in CI |
| C3 | Triggers: webhook, polling, schedule | no lost or duplicate event after a restart |
| C4 | Generator, then the other services | each Manifest passes its tests |
| C5 | AI Plug-in | an agent Flow calls a tool |
| C6 | History, retry and replay of an execution | a failed execution runs again from the App |

Each lot ends with a benchmark: memory at rest, peak memory, CPU cost, throughput and latency. When we compare with an engine that does not read `flows.json`, each Scenario needs an equivalent workflow. The two responses must be equal.

## 4. Requirements

1. All the Spec tests must pass after each lot, without a change to a test.
2. A `flows.json` file without a Connector must give the same result with and without the Catalog.
3. A build without the Connector features must not contain the Executor.
4. An unknown Operation or field must fail at deploy (D8).
5. A Manifest must not run code.
6. The Executor must send the Credentials only to the hosts that the Manifest names.
7. The Credentials must be in `flows_cred.json` (D15), and never in a log or a Msg.
8. Each Operation must have a test against a mock server.
9. Each Manifest must give its source and the license of its source.

## 5. Decisions

- **D35 Connectors with code of our own** (`overview.md`).
- **D36 One Manifest for each service, one Executor for all**.
- **D37 The Catalog is optional**.
- **D38 No Node.js, also not through a bridge**.

## 6. Interfaces

| Item | Use |
|---|---|
| `<userDir>/connectors/*.json` | Manifests (proposed) |
| `nodes_connectors` | cargo feature of the Executor (proposed) |
| `GET /connectors/oauth2/callback` | return address of the OAuth2 login (proposed, new route) |

## 7. Remaining work

- List the `node-red-contrib-*` packages to port first. Check the license of each one before the port.
- Legal check by a lawyer before the first release with Connectors.
