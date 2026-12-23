# Connectors

| Topic | Doc |
|---|---|
| Lexicon, Credentials, Hooks | `overview.md` §2, §3.4, §3.6 |
| Registry and Subflow modules | `palette.md` |
| Benchmark rules | `performance.md` §3.3 |

## 1. Summary

A Connector gives the Nodes of an online service. The cargo feature `nodes_connectors` adds the Executor and five Connectors: GitHub, Google Sheets, Notion, Slack and Telegram. The next lots add databases, triggers, AI and the history of executions (§3.7). The code is new, in Rust, under the Apache License 2.0. The Node-RED contract does not change: same `flows.json`, same Editor, same Admin API routes, same Msg. A Flow that runs today must run in the same way after each lot.

## 2. Concepts

- **Connector**: the Nodes of one online service, for example Slack.
- **Manifest**: the JSON file that describes one Connector: its operations, fields, authentication and pagination. It contains no code.
- **Operation**: one action of a Connector, for example "send a message".
- **Executor**: the Rust code that runs the Operations of all the Manifests.
- **Catalog**: the set of Manifests that the Registry loads.
- **Account**: the configuration Node that holds the Credentials of a service.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    docs[Public API docs] --> manifest[Manifest]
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
5. A field without a value is not in the request. A message property that does not exist is a field without a value.

The Executor sends a request again only when the service refused it (D40):

| Response | Action |
|---|---|
| HTTP 429, or HTTP 403 with `Retry-After` | wait, then try again: 4 tries maximum |
| HTTP 401 with an OAuth2 login | refresh the token, then try again one time |
| all other errors, a timeout, a closed connection | error. A `POST` can have an effect although its response is lost |

The wait comes from the `Retry-After` header, then from the body when the Manifest gives its path. Without them, the wait is 1, 2, then 4 seconds. A wait of more than 60 seconds is an error, because the Node processes one Msg at a time.

For an Operation that gives a list, the Executor reads all the pages. The `limit` property of the Node gives the maximum number of elements. The Executor stops with an error after 1000 pages, or when the service gives the same page again.

The Executor checks the host of each URL: the first request, each redirect and each next page. It follows 5 redirects maximum. A request that is not a `GET` follows only HTTP 307 and 308.

### 3.3 Palette and form

The Registry loads the Manifests of the binary, then those of `<userDir>/connectors/`. A Manifest of the user directory replaces the one with the same `id`. If a Manifest is not valid, the Registry writes the reason in the log and does not load it.

Each Manifest gives one Node set of the module `pnex-flow-connectors`, with two Node types (D39):

- `connector-<id>`: the Node. Its form selects an Operation, then shows the fields of this Operation.
- `connector-<id>-account`: the Account.

The Registry makes the Editor definition from the Manifest (`crates/core/src/runtime/connectors/editor.rs`), and `GET /nodes` serves it. The Editor files do not change. The icons are those of Node-RED.

The deploy fails for an unknown Operation, an unknown field, a bad constant, an empty required field or an Account of another service.

### 3.4 Manifest

```json
{
  "format": 1,
  "id": "example",
  "name": "Example",
  "source": [{"url": "https://example.com/docs", "license": "CC BY 4.0"}],
  "hosts": ["api.example.com"],
  "baseUrl": "https://api.example.com/v1",
  "logins": [{"type": "bearer", "label": "API token"}],
  "errors": {"message": "error.message"},
  "operations": [
    {
      "id": "item.list",
      "name": "List the items",
      "method": "GET",
      "path": "/groups/{group}/items",
      "fields": [
        {"name": "group", "label": "Group", "in": "path", "required": true},
        {"name": "state", "label": "State", "in": "query", "options": ["open", "closed"]}
      ],
      "result": "items",
      "pagination": {"next": {"cursor": {"param": "after", "path": "next"}}, "sizeParam": "limit", "maxSize": 100}
    }
  ]
}
```

| Property | Content |
|---|---|
| `format` | version of the format: `1` |
| `source` | URL and license of each page that the author read |
| `hosts` | hosts that can get the Credentials: `host`, or `host:port` |
| `headers`, `info`, `color`, `icon` | fixed request headers, help text, look of the Node |
| `logins` | `bearer`, `path` (`{token}` in `baseUrl`) or `oauth2` |
| `errors` | paths in the response: `flag` (`false` is an error), `message`, `retryAfter` |
| `fields[].in` | `path`, `query` or `body` |
| `fields[].type` | `string` (default), `number`, `boolean` or `json` (body only) |
| `fields[].key` | name in the request. In a body, `a.b` makes an object in an object |
| `fields[].base64`, `slashes` | send the value as Base64, permit `/` in a path value |
| `result` | path of `msg.payload` in the response. Without it, the full response |
| `pagination.next` | `cursor` (parameter and path), or `{"link": true}` for the `Link` header |

An `oauth2` login has `authorizeUrl`, `tokenUrl`, `scopes`, `scopeSeparator`, `authorizeParams`, `pkce`, `clientAuth` (`body` or `basic`) and `tokenBody` (`form` or `json`).

The Registry refuses a Manifest with an unknown property. Each URL must use HTTPS and a host of `hosts`. Plain HTTP is permitted only for the local machine.

These Operations exist. They do not cover the full API of a service.

| Connector | Operations |
|---|---|
| GitHub | `issue.create`, `issue.get`, `issue.update`, `issue.list`, `comment.create`, `comment.list`, `pull.create`, `pull.list`, `repo.get`, `repo.list`, `file.get`, `file.put`, `release.create`, `release.list` |
| Google Sheets | `rows.get`, `rows.append`, `rows.update`, `rows.clear`, `spreadsheet.get`, `spreadsheet.create` |
| Notion | `page.create`, `page.get`, `page.update`, `block.list`, `block.append`, `database.get`, `data_source.get`, `data_source.query`, `search` |
| Slack | `message.send`, `message.update`, `message.delete`, `message.list`, `message.replies`, `reaction.add`, `channel.list`, `user.list`, `user.find` |
| Telegram | `message.send`, `photo.send`, `document.send`, `location.send`, `message.edit`, `message.delete`, `callback.answer`, `chat.get` |

### 3.5 OAuth2 login

```mermaid
sequenceDiagram
    participant U as Browser
    participant P as PNeX Flow
    participant S as Online service
    U->>P: POST /connectors/oauth2/login
    P-->>U: URL with state and PKCE challenge
    U->>S: log in and accept
    S-->>U: redirect with code and state
    U->>P: GET /connectors/oauth2/callback
    P->>S: code, client secret, PKCE verifier
    S-->>P: access token and refresh token
    P->>P: save flows_cred.json
```

1. Make an OAuth2 client in the settings of the service.
2. Copy the redirect URL from the Account form into these settings.
3. Enter the client id and the client secret in the Account, then deploy.
4. Open the Account again, then select **Log in**.

The callback route has no Editor login, because the browser comes from the service. Its `state` is random, for one use, and it is valid for 10 minutes. PKCE is on for GitHub and Google Sheets. Slack permits PKCE only for public clients, and Notion does not document it.

The Account refreshes a token 60 seconds before its end, or after an HTTP 401. Requests at the same time share one refresh. The Engine saves the new tokens at once: in `flows_cred.json`, or in the active Project.

**Caution:** Put an Account with an OAuth2 login outside of a Subflow. Each Subflow instance has its own copy of the Account, so the login cannot find it and the Node gives an error.

### 3.6 Origin of the content

1. Write each Manifest from the public documentation or the public API spec of the service.
2. Record the source URL and its license in the Manifest.
3. Do not copy or translate code, texts, tests or icons of a product without an open source license.
4. Do not show the source of such a product to the author of the code, person or AI agent.

**Danger:** Do not translate such code to Rust. A translation can be a derivative work, and the license of the original then applies to PNeX Flow.

### 3.7 Lots

| Lot | Content | Exit test |
|---|---|---|
| C1 (in the code) | Manifest format, Executor, OAuth2, pagination, retry. Slack, GitHub, Telegram, Notion, Google Sheets | the five Connectors run from the Editor |
| C2 | PostgreSQL, MySQL, Redis, MongoDB, mail (`databases.md`, in the code) | tests against real servers in CI |
| C3 | Triggers: webhook, polling, schedule | no lost or duplicate event after a restart |
| C4 | Generator, then the other services | each Manifest passes its tests |
| C5 | AI Plug-in (`ai.md`) | an agent Flow calls a tool |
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
- **D39 One Node and one Account for each Connector**: a selection gives the Operation. The palette stays short.
- **D40 The Executor repeats only a request that the service refused**: no double effect of a `POST`.

## 6. Interfaces

| Item | Use |
|---|---|
| `<userDir>/connectors/*.json` | Manifests of the user, loaded at the start |
| `crates/core/connectors/*.json` | Manifests in the binary |
| `nodes_connectors` | cargo feature of the Executor and the Connectors |
| `POST /connectors/oauth2/login` | `{account, redirectUri}` gives `{url}`. Permission `flows.write` |
| `GET /connectors/oauth2/callback` | return address of the OAuth2 login, without an Editor login |
| `RegistryBuilder::with_connector` | an embedder adds a Manifest |
| `Engine::set_credentials_writer` | an embedder saves the refreshed tokens. `Engine::with_flows_file` sets the file |

## 7. Remaining work

- List the `node-red-contrib-*` packages to port first. Check the license of each one before the port.
- Legal check by a lawyer before the first release with Connectors.
- Test the five Connectors with real accounts. The tests use a mock server only.
- Use the proxy and the `tls-config` Node in the Executor. It connects directly, with the root certificates of Mozilla.
- Keep connections open between requests. Each request opens a new connection.
- Upload a file (`multipart/form-data`), for example a photo to Telegram.
- Run the benchmark of lot C1.
