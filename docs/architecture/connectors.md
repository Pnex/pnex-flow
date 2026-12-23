# Connectors

| Topic | Doc |
|---|---|
| Lexicon, Credentials, Hooks | `overview.md` §2, §3.4, §3.6 |
| Registry and Subflow modules | `palette.md` |
| Benchmark rules | `performance.md` §3.3 |

## 1. Summary

A Connector gives the Nodes of an online service. The cargo feature `nodes_connectors` adds the Executor and five Connectors: GitHub, Google Sheets, Notion, Slack and Telegram. Each of the five also has a trigger Node, which starts a Flow when something happens in the service (§3.6). The other services are files of the Catalog that the user installs (§3.9). `connectors-catalog.md` gives the list. The databases and the mail are in `databases.md`. The history of executions is in `executions.md`. The next groups of services come later (§3.8). The code is new, in Rust, under the Apache License 2.0. The Node-RED contract does not change: same `flows.json`, same Editor, same Admin API routes, same Msg. A Flow that runs today must run in the same way after each lot.

## 2. Concepts

- **Connector**: the Nodes of one online service, for example Slack.
- **Manifest**: the JSON file that describes one Connector: its operations, fields, authentication and pagination. It contains no code.
- **Operation**: one action of a Connector, for example "send a message".
- **Executor**: the Rust code that runs the Operations of all the Manifests.
- **Catalog**: the Manifests of the directory `connectors/`. The Registry loads those that the user installs.
- **Selection**: the file that says which parts of an API specification go into a Manifest.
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
2. A field of the form accepts the Node-RED property types: text, `msg`, `flow`, `global`, JSONata and environment variable. A file is a buffer or a text.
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

For an Operation that gives a list, the Executor reads all the pages. The `limit` property of the Node gives the maximum number of elements. The Executor stops with an error after 1000 pages, or when the service gives the same page again. If the service counts the pages, the list ends at an empty page. Thus a short page does not lose elements.

If a response has no body, `msg.payload` is `null`.

The Executor checks the host of each URL (§3.4): the first request, each redirect and each next page. It follows 5 redirects maximum. A request that is not a `GET` follows only HTTP 307 and 308.

### 3.3 Palette and form

The Registry loads the Manifests of the binary, then those of `<userDir>/connectors/`. A Manifest of the user directory replaces the one with the same `id`. If a Manifest is not valid, the Registry writes the reason in the log and does not load it.

Each Manifest gives one Node set of the module `pnex-flow-connectors`, with two or three Node types (D39, D44):

- `connector-<id>`: the Node. Its form selects an Operation, then shows the fields of this Operation.
- `connector-<id>-account`: the Account.
- `connector-<id>-trigger`: the trigger Node, if the Manifest has Triggers. It has no input and one output.

The Registry makes the Editor definition from the Manifest (`crates/core/src/runtime/connectors/editor.rs`), and `GET /nodes` serves it. The Editor files do not change. The icons are those of Node-RED.

The App makes its form from the property `connector` of the `registerType` calls (`ui/src/connector.rs`). The Editor ignores this property. The two forms use the same data and must write the same properties:

| Property of `connector` | Content |
|---|---|
| `name` | name of the service |
| `select` | `operation` or `trigger`: the property that selects an item. An Account does not have it |
| `items` | the Operations or the Triggers, each with its fields |
| `logins`, `settings` | the logins and the settings of an Account |

When the user selects another Operation, the form keeps the values that are entered. A field with the same name keeps its value. At the end, the Node keeps only the fields of the selected Operation that have a value. The `limit` stays only for a list, and the `interval` only for a Poll.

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
| `hosts` | hosts that can get the Credentials: `host`, or `host:port`. `{name}` is a setting |
| `settings` | values of the Account that are not secret: `name`, `label`, `default`, `options`, `placeholder`, `server` |
| `bodyType` | `json` (default), `form`, `multipart` or `none`. An Operation can have another one |
| `headers`, `info`, `color`, `icon` | fixed request headers (`{date}` is the time of the request), help text, look of the Node |
| `logins` | see the next table |
| `errors` | paths in the response: `flag` (`false` is an error), `list` (an element is an error), `message`, `retryAfter` |
| `operations[].baseUrl`, `query`, `headers`, `body` | another address, and the constant parts of the request |
| `operations[].response` | `json` (default), `xml` (see below), `text`, or `binary`: the payload is then a buffer |
| `operations[].errorList` | one more path as `errors.list` |
| `fields[].in` | `path`, `query`, `body`, `headers`, `content` (the value is the full body) or `filename` (of a `multipart` body) |
| `fields[].type` | `string` (default), `number`, `boolean`, `json` or `file` (the last two in the body only) |
| `fields[].key` | name in the request. In a body, `a.b` makes an object in an object |
| `fields[].base64`, `slashes` | send the value as Base64, permit `/` in a path value |
| `result` | path of `msg.payload` in the response. Without it, the full response |
| `pagination.next` | see the table of the pages |
| `pagination.sizeParam`, `maxSize` | parameter for the size of a page, and its maximum |
| `pagination.omitsEmpty` | `true`: the service omits an empty list, so a response without `result` is an empty page (D52) |
| `pagination.more` | path of a boolean. The list ends when it is not `true`, or not `false` for `!path` |

The header `Content-Type` of a `content` value can be a field or a constant. A body in JSON can have another JSON type as a constant, for example `application/json-patch+json`.

The Executor changes an `xml` response to JSON with these rules (D58). They are the ones of the `xml` Node with `explicitArray` and `explicitRoot` off:

1. The response is the content of the root element.
2. An element with a text only is a text, also when it is a number. An empty element is an empty text.
3. An element with attributes is an object: `$` has the attributes, and `_` has the text.
4. An element that comes more than one time is an array. In a list with `pagination`, one element is also an array.

A path has dots: `errors.0.message`. A key that has dots itself comes first: `@odata.nextLink`.

| Login | Where the Credentials go |
|---|---|
| `bearer` | `Authorization: Bearer <token>` |
| `path` | `{token}` in `baseUrl` |
| `header`, `query` | `values`: names of headers or parameters, with `{token}` and `{user}` in their values |
| `body` | `values`: names of the properties of the body, as for `header`. In a `GET`, they are parameters of the query (D54) |
| `basic` | `Authorization: Basic`, from `user` (`{user}`) and `password` (`{token}`) |
| `jwt` | `Authorization: <scheme> <JWT>`. The runtime signs the JWT for each request (D56) |
| `aws` | `Authorization` with an AWS Signature Version 4, from the access key id and the secret access key (D57) |
| `session` | the runtime sends the Credentials to `url` one time and gets a token. `values` are the headers with this token (D59) |
| `none` | the service has no login. The Account has no Credentials (D59) |
| `oauth2` | bearer token of a login in the browser (§3.5) |
| `client` | bearer token of the client id and the client secret, without a browser. It is in memory only |

`userLabel` is the label of the second value of an Account. It is an open text for `basic` and `session`, and a password for the other logins.

| Pages | Next page |
|---|---|
| `cursor` | `param` gets the value at `path` of the response |
| `link` | the `Link` header |
| `url` | the URL at this path of the response. It can be relative |
| `page` | `param` counts the pages from `start` |
| `offset` | `param` counts the elements |
| `last` | `param` gets the value at `path` of the last element |

An `oauth2` login has `authorizeUrl`, `tokenUrl`, `scopes`, `scopeSeparator`, `authorizeParams`, `pkce`, `clientAuth` (`body` or `basic`) and `tokenBody` (`form` or `json`). It can have `headers` with `{extra}` or `{clientId}`. `extraLabel` is the label of the third value of the Account, for example a developer token (D59).

A `client` login has the same properties, without `authorizeUrl`, `authorizeParams` and `pkce`. It can also have `tokenHeader`: the header that has the token, in place of `Authorization: Bearer`. `tokenParams` gives more parameters of the token request. A `{name}` in their values is a setting. A `grant_type` there replaces `client_credentials`, for example with `account_credentials` (D55).

A `jwt` login has `scheme` and `audience`. The token of the Account is `id:secret`, with the secret in hexadecimal. The JWT uses HS256, has the id in `kid` and ends after 5 minutes.

An `aws` login has `userLabel`, `service` (the name of the service in the signature) and `region` (a constant or a setting). The Executor signs each URL after the check of its host, so a redirect has its own signature. The secret access key never leaves the machine. The third value of the Account is the session token of a temporary key. The user can leave it empty (D59).

For the service `s3`, the signature encodes the path one time only, and `x-amz-content-sha256` has the hash of the body (D58). The Manifests put the bucket in the path, not in the host.

A `session` login has `url`, `body` (JSON, with `{token}` and `{user}`), `token` (the path of the token in the response) and `values`. The token is in memory only. The Executor makes a new session after an HTTP 401. If the token is a JWT, it also makes one before its end. This request follows no redirect.

The Registry refuses a Manifest with an unknown property. Each URL must use HTTPS and a host of `hosts`. Plain HTTP is permitted only for the local machine.

#### A host that comes from the Account

Some services have one host for each customer. A setting gives this part of `hosts`, `baseUrl`, `authorizeUrl` and `tokenUrl` (D48):

| Setting | Place in `hosts` | Permitted value |
|---|---|---|
| a label | `{name}.example.com`: the first label, before a domain of the Manifest | letters, digits and `-`, 63 characters maximum |
| with `options` | everywhere | one of the options of the Manifest |
| `server: true` | `{name}`: the full host | the address of one server, with HTTPS |
| only in a path | not in `hosts` | letters, digits, `-`, `_` and `.` |

The deploy puts the values in the Manifest, then it checks each URL again. The result is a fixed list of hosts for this Account. The rules for the first request, the redirects and the next pages do not change: same host, same port, HTTPS.

**Caution:** The token of an Account goes to the server that its setting gives. A person who can deploy can change this setting, as with the `http request` Node. Give the permission `flows.write` only to persons that you trust.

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
| C4 (first part in the code) | Generator, Catalog (§3.9) and four waves of services (`connectors-catalog.md`), then the services of its §3 | each Manifest passes its tests |
| C5 | AI Plug-in (`ai.md`) | an agent Flow calls a tool |
| C6 (in the code) | History, retry and replay of an execution (`executions.md`) | a failed execution runs again from the App |

Each lot ends with a benchmark: memory at rest, peak memory, CPU cost, throughput and latency. When we compare with an engine that does not read `flows.json`, each Scenario needs an equivalent workflow. The two responses must be equal.

### 3.9 Catalog

The binary has the five Connectors of lot C1. The other Manifests are files in `connectors/` of the repository, and in `shared/connectors/` of a release (D47). They cost nothing before the installation.

To install a Connector:

1. Copy `<id>.json` to `<userDir>/connectors/`.
2. Start PNeX Flow again.
3. Look for the Node in the category `connectors` of the palette.

If a Flow uses a Connector that is not installed, its Nodes have an unknown type, as in Node-RED.

#### Cost

These are the medians of 7 starts of a release build with the feature `full`, on a desktop computer. PSS is the memory at rest without a Flow. The last row has copies of the Manifests with other ids.

| Installed | PSS | Time to the first connection | HTML of `GET /nodes` |
|---|---|---|---|
| 5, only those of the binary | 18.6 MB | 51 ms | 0.78 MB |
| 68 | 23.2 MB | 68 ms | 2.12 MB |
| 128 | 25.9 MB | 71 ms | 3.31 MB |
| 188, the full Catalog | 29.5 MB | 83 ms | 4.51 MB |
| 250 | 32.9 MB | 84 ms | 5.83 MB |

Other programs used the computer during these starts, so compare the times of this table only with each other. On a quiet computer, before the second wave, the start took 6 ms without a Connector and 14 ms with 68.

The 183 Manifests of the Catalog are 1.26 MB of text, so the binary (41.4 MB) would grow by this value at most. The memory and the HTML that each Editor reads cost more. Each Connector adds about 60 KB of memory and 20 KB of HTML. Thus only the installed Connectors are loaded.

#### Files

| Path | Content |
|---|---|
| `connectors/selections/<id>.yaml` | the Selection: written by hand |
| `connectors/selections/specs.json` | version, date and SHA-256 of each specification: generated |
| `connectors/<id>.json` | the Manifest: generated |
| `connectors/cases/<id>.json` | the request that each Operation must send: generated |
| `connectors-catalog.md` | the table of the services: generated |

```mermaid
---
config:
  layout: elk
---
flowchart LR
    spec[API specification] --> tool[connector_gen.py]
    selection[Selection] --> tool
    tool --> manifest[Manifest]
    tool --> cases[Test cases]
    manifest --> test[Test with the mock server]
    cases --> test
```

#### Add a service

1. Find the official specification: OpenAPI 3, Swagger 2, a Google discovery document or a GraphQL schema. Read its license and the terms of the API.
2. Show its operations: `uv run python scripts/connector_gen.py look <file> [text]`.
3. Write the Selection. Copy the form of a service that has the same type of login.
4. Make the files: `task connectors -- <id>`.
5. Run `cargo test -p pnex-flow-core --features nodes_connectors connectors`.
6. Make the table: `uv run python scripts/connector_gen.py table`.

A Selection has the properties of a Manifest at its top. An Operation is short:

```yaml
spec: {url: "https://example.com/openapi.yaml", license: MIT}
pagination: {next: {page: {param: page, start: 1}}, sizeParam: per_page, maxSize: 100}
operations:
  - item.list: GET /groups/{group}/items
    name: List the items
    fields: {group: Group, state: State, since: Created after (2026-01-31)}
    list: items
```

A field is `Label* <type> @place (example)`. The type, the place, the options and `*` (required) come from the specification. `list` gives the path of the list and adds `pagination`.

The tool stops with an error for these cases:

- a path, a parameter or a property of the body that is not in the specification
- a required value that has no field
- another type or another option than in the specification
- a result, a cursor or a page size that the response or the parameter does not permit
- a GraphQL query, a variable or a result that is not in the schema.

Some specifications do not show the next page. Others do not have the parameter that selects a page. Then the author reads the docs and puts the paths, the parameters and the headers in `documented`. An Operation that only the docs have starts with `docs:`, for example `docs:GET /v1/search`.

An entry of `spec` can have `files: true`: the specification has parts in other files of the same server, and the tool puts them in one document. `server` gives the address of the server when the specification does not have it.

Without a specification, the Selection has no `spec`. Then the author gives each type, and `source` names each page of the documentation.

`connector_gen.py check` makes the files again and compares them. It needs the network, so it is not in CI. It also says when a specification changed. The tool never runs a part of a specification, and the specifications stay in `target/connector-specs/`.

## 4. Requirements

1. All the Spec tests must pass after each lot, without a change to a test.
2. A `flows.json` file without a Connector must give the same result with and without the Catalog.
3. A build without the Connector features must not contain the Executor.
4. An unknown Operation or field must fail at deploy (D8).
5. A Manifest must not run code.
6. The Executor must send the Credentials only to the hosts that the Manifest names, or to the one server of the Account (§3.4).
7. The Credentials must be in `flows_cred.json` (D15), and never in a log or a Msg.
8. Each Operation must have a test against a mock server.
9. Each Manifest must give its source and the license of its source.
10. A trigger Node must write an Event to the disk before the service gets HTTP 200 and before the Flow gets the Event.
11. A normal restart must not lose an Event and must not give it two times to the next Node.
12. A Webhook must refuse a request without a valid signature.
13. The first start of a Trigger must not give old Events.
14. A restart must not make a Webhook again that is in the service.
15. A Manifest of the Catalog must not be in the binary, and it must not use memory before the user installs it.

## 5. Decisions

- **D51 Connectors with code of our own** (`overview.md`).
- **D36 One Manifest for each service, one Executor for all**.
- **D37 The Catalog is optional**.
- **D38 No Node.js, also not through a bridge**.
- **D39 One Node and one Account for each Connector**: a selection gives the Operation. The palette stays short.
- **D40 The Executor repeats only a request that the service refused**: no double effect of a `POST`.
- **D43 A Trigger gives an Event at least one time**: the State file has the Event before the service gets its answer. The ids remove the duplicates.
- **D44 A separate trigger Node for each Connector**: it has no input. If the API permits it, the runtime makes and removes the Webhook.

- **D47 The Catalog is files outside the binary, and a tool makes them**: the user installs a Manifest with a copy. The tool compares each Selection with the official specification.
- **D48 A host of the Account is one label, one option or one server**: the deploy makes a fixed list of hosts from it. The rule for the Credentials stays.

- **D52 A Manifest says when a service omits an empty list**: `omitsEmpty` makes an empty page of a response without `result`. Without it, this response is an error, so a wrong path is not silent.
- **D54 A login can be in the body**: the Executor adds its values after the ones of the Operation. The Registry refuses an Operation with a field or a constant of the same name.
- **D55 A `client` login can have another grant**: the Manifest gives constant parameters and settings for the token request. The client id, the client secret and the scopes stay out of `tokenParams`.
- **D56 The runtime signs a JWT with a short life**: only HS256, from an id and a secret in one value. The service gets the JWT, not the secret.
- **D57 The Executor signs the requests of AWS**: Signature Version 4 for the services with JSON. The vectors of the AWS test suite check it. The regions are the options of a setting, so the hosts stay in the Manifest.
- **D58 The Executor reads XML and signs for S3**: the `xml` Node already has the parser and the rule, so no dependency is added. The examples of the S3 documentation check the signature.
- **D59 A login can start a session, have a third value or have no value**: the Credentials of a session go to one URL. A Manifest without a login must say so with `none`.

## 6. Interfaces

| Item | Use |
|---|---|
| `<userDir>/connectors/*.json` | Manifests of the user, loaded at the start |
| `crates/core/connectors/*.json` | Manifests in the binary |
| `connectors/` | the Catalog (§3.9) |
| `scripts/connector_gen.py` | makes and checks the Catalog. `task connectors` |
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
- Test the Connectors and their Triggers with real accounts. The tests use a mock server only.
- Use the proxy and the `tls-config` Node in the Executor. It connects directly, with the root certificates of Mozilla.
- Keep connections open between requests. Each request opens a new connection.
- Upload a photo or a file to Telegram: the format permits it now.
- Decide if a server of the local network can use plain HTTP. Now the address must use HTTPS, also for Home Assistant.
- Install a Connector from the App, without a copy of the file.
- Add the services that stay out for now (`connectors-catalog.md` §3).
- Measure a Flow that calls a Connector. `docs/journal/2026-12-23-benchmark-connectors.md` measures the engine only.
- Decide if the Webhook address must be free of `httpNodeAuth`. Now the deploy refuses the two together.
- Remove the Webhook of a Node that was deleted while the runtime was stopped.
