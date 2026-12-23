# Connectors

| Topic | Doc |
|---|---|
| Lexicon, Credentials, Hooks | `overview.md` §2, §3.4, §3.6 |
| Registry and Subflow modules | `palette.md` |
| Benchmark rules | `performance.md` §3.3 |

## 1. Summary

A Connector gives the Nodes of an online service. The cargo feature `nodes_connectors` adds the Executor and five Connectors: GitHub, Google Sheets, Notion, Slack and Telegram. Each of the five also has a trigger Node, which starts a Flow when something happens in the service (§3.6). The databases and the mail are in `databases.md`. The next lots add more services, AI and the history of executions (§3.8, `executions.md`). The code is new, in Rust, under the Apache License 2.0. The Node-RED contract does not change: same `flows.json`, same Editor, same Admin API routes, same Msg. A Flow that runs today must run in the same way after each lot.

## 2. Concepts

- **Connector**: the Nodes of one online service, for example Slack.
- **Manifest**: the JSON file that describes one Connector: its operations, fields, authentication and pagination. It contains no code.
- **Operation**: one action of a Connector, for example "send a message".
- **Executor**: the Rust code that runs the Operations of all the Manifests.
- **Catalog**: the set of Manifests that the Registry loads.
- **Account**: the configuration Node that holds the Credentials of a service.
- **Trigger**: one source of events of a Connector, for example "new row".
- **Event**: one fact that a Trigger gives to the Flow, with an id. One Event is one Msg.
- **Webhook**: an HTTP request that the service sends to PNeX Flow for each Event.
- **Poll**: a request that PNeX Flow sends at an interval to read the new Events.
- **State file**: the file of one trigger Node, with its position in the service and the Events that the Flow did not take.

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
| Triggers | about 100 Nodes | Webhook and Poll in the Manifest. The `inject` Node has the schedule |
| History, retry, replay of an execution | one store | a Recorder in the runtime (`executions.md`) |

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

Each Manifest gives one Node set of the module `pnex-flow-connectors`, with two or three Node types (D39, D44):

- `connector-<id>`: the Node. Its form selects an Operation, then shows the fields of this Operation.
- `connector-<id>-account`: the Account.
- `connector-<id>-trigger`: the trigger Node, if the Manifest has Triggers. It has no input and one output.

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

The property `triggers` is optional. §3.6 describes it.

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

### 3.6 Triggers

```mermaid
sequenceDiagram
    participant S as Online service
    participant T as Trigger Node
    participant D as State file
    participant F as Next Node
    alt Webhook
        S->>T: signed request
        T->>D: write the Event
        T-->>S: HTTP 200
    else Poll
        T->>S: request with the position
        S-->>T: Events
        T->>D: write the Events and the new position
    end
    T->>F: Msg
    F-->>T: the Msg is out of the queue
    T->>D: remove the Event
```

The Msg has `payload` (the Event), `topic` (the type of the Event, or the id of the Trigger) and `eventId`.

| Connector | Trigger | Mode | Id of the Event |
|---|---|---|---|
| GitHub | `repository.event` | Webhook, made by the runtime | `X-GitHub-Delivery` |
| Google Sheets | `row.added` | Poll, 60 s | row number in the range |
| Notion | `page.created` | Poll, 60 s | page id |
| Notion | `page.updated` | Poll, 60 s | page id and time of the change |
| Notion | `event` | Webhook, made by the user | `id` |
| Slack | `event` | Webhook, made by the user | `event_id` |
| Telegram | `update.poll` | Poll, the service keeps the request open for 50 s | `update_id` |
| Telegram | `update.webhook` | Webhook, made by the runtime | `update_id` |

**Schedule.** There is no schedule Trigger. The `inject` Node has an interval, a cron expression and a start with the Flow. Connect it to an Operation.

#### Guarantee

"Exactly one time" does not exist between two systems. The guarantee is **at least one time, up to the next Node** (D43):

| Case | Result |
|---|---|
| Normal stop, restart or deploy | no Event is lost, and no Event comes two times |
| Crash after the write, before the Flow took the Event | the Event comes after the restart |
| Crash after the Flow took the Event | the Events of the last second can come again, with the same `eventId`. With a slow Node this time is longer: until the next removal |
| The service sends an Event again | the Node drops it, if its id is in the last 1000 ids |
| The service gives an error | the position does not move. The Node tries again after 5 s, then two times longer each time, 300 s maximum |
| The State file cannot be written | the service gets HTTP 503, or the Poll fails. The Flow gets nothing |
| The State file cannot be read | an error for the `catch` Nodes, then a first start |

The guarantee has these limits:

1. It ends when the next Node takes the Msg. The Msgs in a Flow are in memory only, as in Node-RED. A stop loses them.
2. If the output has more than one wire and the stop comes between two of them, one Node can get the Event two times.
3. A Flow that must not do an action two times must compare `eventId` with its own data.
4. If a deploy changes the Trigger or the Account, the State starts again. For Notion and Google Sheets polls, a changed field does this too. The Events that are already in the file still go to the Flow.
5. The State file is removed when a deploy removes the Node.

**First start.** The Flow gets no old Event. The first Poll only records the position. The first `setWebhook` of Telegram drops the waiting updates. The first Poll of `page.updated` can give the changes of the last 2 minutes later.

#### Limits of each service

| Service | An Event can be lost when |
|---|---|
| GitHub | the delivery is older than the ones that the API lists, or than the last 1000. GitHub does not repeat a delivery, so the runtime asks for the failed ones again 15 s after each start and after each HTTP 503 |
| Slack | PNeX Flow is stopped for more than about 5 minutes. Slack repeats an event 3 times only. Set "Delayed Events" in the Slack app to get a repeat each hour for 24 hours |
| Telegram | PNeX Flow is stopped for more than 24 hours. The number of attempts of a webhook is not documented |
| Notion webhook | PNeX Flow is stopped for more than about 24 hours. Events can come in another order |
| Notion Poll | Notion shows a page more than 5 minutes after its time, or the clock of the machine is wrong. The changes of a page in one minute are one Event, and only the last of the changes between two Polls comes |
| Google Sheets | somebody deletes or inserts a row between two Polls. A row has no id, so only the number of rows shows a new one. The Flow gets the cells that are there at the time of the Poll |

#### Webhook

The address is `<httpNodeRoot>/connectors/webhook/<node id>`. The form shows it. The setting `web.connectorPublicUrl` gives the public address of `httpNodeRoot`, for example `https://flows.example.com`. It must use HTTPS. A Webhook that the runtime makes needs it. For the others it only changes the address in the form.

1. The Node reads the body, with the size limit `apiMaxLength` (HTTP 413) and a time limit of 10 s.
2. It checks the signature on the raw body, in constant time. For Slack, the time of the request must be less than 5 minutes from the clock. A request that is not valid gets HTTP 401. The status of the Node shows it.
3. It answers a challenge (Slack `url_verification`).
4. It writes the Event, then answers HTTP 200. It does not wait for the Flow.
5. When 100 Events wait for the Flow, the service gets HTTP 503.

| Service | Set up |
|---|---|
| GitHub, Telegram | Deploy. The runtime makes the Webhook. Its secret comes from the token of the Account with a one-way function, and is not stored |
| Slack | Enter the signing secret of the Slack app and deploy. Then copy the address to `Event Subscriptions`. One Slack app has one address, so use one Node for each app |
| Notion | Deploy, then copy the address to a new subscription. Notion sends a verification token to the Node. Open the Node again and copy this token to Notion |

The runtime does not make the Webhook again at a restart. It reads the list of the service, then changes the Webhook only if the form, the address or the secret changed. It makes a Webhook again that somebody deleted. A deploy without the Node removes the Webhook.

**Caution:** Deploy the removal of a GitHub or Telegram trigger Node while the runtime operates and the Account is correct. If you delete it from the file while the runtime is stopped, the Webhook stays in the service.

**Danger:** Before Notion sends its token, the Node accepts the first token that comes. Keep the address secret until the subscription is active, and compare the token of the form with Notion. If it is not the correct one, clear the field and deploy.

GitHub and Notion do not sign the time of a request. A person who has a copy of an old signed request can send it again when its id is not in the last 1000 ids.

The deploy refuses a trigger Node in a Subflow, without a user directory, and a Webhook with `httpNodeAuth` or without node routes. A field of a Trigger is a constant or an environment variable, because there is no Msg.

Two trigger Nodes can use one Account. Telegram is different: it gives each update to one receiver, so the second Node gives an error.

#### Format

```json
"triggers": [
  {
    "id": "item.added",
    "name": "New item (polling)",
    "fields": [{"name": "group", "label": "Group", "required": true}],
    "poll": {
      "request": {
        "method": "GET",
        "path": "/groups/{group}/items",
        "query": {"since": "{cursor}"},
        "result": "items"
      },
      "interval": 60,
      "cursor": {"time": {"path": "created", "id": ["id"], "overlap": 300}}
    }
  }
]
```

| Property | Content |
|---|---|
| `exclusive` | the service gives an Event to one receiver only |
| `poll.request` | `method`, `path`, `query`, `body`, `result` and `pagination`. `{name}` is a field, `{cursor}` the position, `{wait}` the time of a long request |
| `poll.interval`, `long` | seconds between two Polls. With `long`, the service keeps the request open for this time |
| `poll.cursor` | `{"offset": path}` for ids that increase, `{"count": path}` for a list that grows, or `time` |
| `cursor.time` | `path` of the time, `id` paths, `overlap` (seconds to read again), `delay` (age of an Event before the Flow gets it) |
| `webhook.verify` | `hmac` (`header`, `prefix`, `timestamp`), or `token` (`header`). The hash is SHA-256 |
| `webhook.id`, `topic` | `{"header": name}` or `{"body": path}` |
| `webhook.ignore`, `result` | topics that are not Events, path of `msg.payload` |
| `webhook.secret`, `handshake` | label of the secret in the form, path of the secret in the first request |
| `webhook.challenge` | `when` (`path`, `is`) and `reply`: the path of the text to send back |
| `webhook.register` | requests `find`, `create`, `update`, `remove`, with `{url}`, `{secret}`, `{hook}` and `{first}`. `recover` asks for the failed deliveries again |

A Trigger has a `webhook` or a `poll`. A Webhook has a `secret` or a `register`. The Registry refuses an unknown property and an unknown `{name}`.

### 3.7 Origin of the content

1. Write each Manifest from the public documentation or the public API spec of the service.
2. Record the source URL and its license in the Manifest.
3. Do not copy or translate code, texts, tests or icons of a product without an open source license.
4. Do not show the source of such a product to the author of the code, person or AI agent.

**Danger:** Do not translate such code to Rust. A translation can be a derivative work, and the license of the original then applies to PNeX Flow.

### 3.8 Lots

| Lot | Content | Exit test |
|---|---|---|
| C1 (in the code) | Manifest format, Executor, OAuth2, pagination, retry. Slack, GitHub, Telegram, Notion, Google Sheets | the five Connectors run from the Editor |
| C2 | PostgreSQL, MySQL, Redis, MongoDB, mail (`databases.md`, in the code) | tests against real servers in CI |
| C3 (in the code) | Triggers: Webhook and Poll (§3.6) | no lost or duplicate Event after a normal restart |
| C4 | Generator, then the other services | each Manifest passes its tests |
| C5 | AI Plug-in (`ai.md`) | an agent Flow calls a tool |
| C6 (in the code) | History, retry and replay of an execution (`executions.md`) | a failed execution runs again from the App |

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
10. A trigger Node must write an Event to the disk before the service gets HTTP 200 and before the Flow gets the Event.
11. A normal restart must not lose an Event and must not give it two times to the next Node.
12. A Webhook must refuse a request without a valid signature.
13. The first start of a Trigger must not give old Events.
14. A restart must not make a Webhook again that is in the service.

## 5. Decisions

- **D51 Connectors with code of our own** (`overview.md`).
- **D36 One Manifest for each service, one Executor for all**.
- **D37 The Catalog is optional**.
- **D38 No Node.js, also not through a bridge**.
- **D39 One Node and one Account for each Connector**: a selection gives the Operation. The palette stays short.
- **D40 The Executor repeats only a request that the service refused**: no double effect of a `POST`.
- **D43 A Trigger gives an Event at least one time**: the State file has the Event before the service gets its answer. The ids remove the duplicates.
- **D44 A separate trigger Node for each Connector**: it has no input. If the API permits it, the runtime makes and removes the Webhook.

## 6. Interfaces

| Item | Use |
|---|---|
| `<userDir>/connectors/*.json` | Manifests of the user, loaded at the start |
| `crates/core/connectors/*.json` | Manifests in the binary |
| `<userDir>/connectors-state/<node id>.json` | State file of a trigger Node. It contains Events, so only its owner can read it |
| `POST <httpNodeRoot>/connectors/webhook/<node id>` | address of a Webhook, also in the headless mode |
| `web.connectorPublicUrl` | setting: the public address of `httpNodeRoot` |
| `nodes_connectors` | cargo feature of the Executor and the Connectors |
| `POST /connectors/oauth2/login` | `{account, redirectUri}` gives `{url}`. Permission `flows.write` |
| `GET /connectors/oauth2/callback` | return address of the OAuth2 login, without an Editor login |
| `RegistryBuilder::with_connector` | an embedder adds a Manifest |
| `Engine::set_credentials_writer` | an embedder saves the refreshed tokens. `Engine::with_flows_file` sets the file |

## 7. Remaining work

- List the `node-red-contrib-*` packages to port first. Check the license of each one before the port.
- Legal check by a lawyer before the first release with Connectors.
- Test the five Connectors and their Triggers with real accounts. The tests use a mock server only.
- Use the proxy and the `tls-config` Node in the Executor. It connects directly, with the root certificates of Mozilla.
- Keep connections open between requests. Each request opens a new connection.
- Upload a file (`multipart/form-data`), for example a photo to Telegram.
- Run the benchmarks of the lots C1 and C3.
- Decide if the Webhook address must be free of `httpNodeAuth`. Now the deploy refuses the two together.
- Remove the Webhook of a Node that was deleted while the runtime was stopped.
