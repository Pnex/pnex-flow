# Executions

| Topic | Doc |
|---|---|
| Lexicon, security of the web server, Storage | `overview.md` §2, §3.7, §3.8 |
| The App | `ui.md` |
| Lots of the Connectors | `connectors.md` §3.8 |

## 1. Summary

The runtime can record what each start Msg did in the Flows: the Nodes that ran, their times and their errors. The user sees this history in the App, and can run an Execution again. Node-RED does not have this function. It is behind the cargo feature `executions`, and it is off until a setting enables it. It adds no property to a Msg.

## 2. Concepts

- **Execution**: all that one start Msg causes in the Flows, from its first Wire to the end of its last copy.
- **Start Node**: the Node that sent the start Msg, for example an `inject` Node.
- **Recorder**: the part of one Engine that follows its Executions and writes them.
- **History**: the files of the Recorder, with the Executions that are finished.
- **Run again**: to send the recorded start Msg from the same Start Node one more time. It makes a new Execution.
- **Delivery token**: a counter that all the copies of a Msg share in the runtime (`crates/core/src/runtime/model/delivery.rs`). A Msg that a Node makes from another Msg has the same token.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    start[Start Node] -->|start Msg with a token| nodes[Nodes]
    nodes -->|time, error| rec[Recorder, in memory]
    nodes -->|last copy dropped| rec
    rec --> writer[Writer thread]
    writer -->|one JSON line| files[History files]
    app[App] --> admin[Admin API]
    files --> admin
    rec --> admin
    admin -->|Run again| start
```

## 3. Operation

### 3.1 The start and the end

1. An Execution starts when a Node sends a Msg that does not come from another Msg. The output port must have a Wire.
2. Each Node that takes a Msg of the Execution adds a step to it. A Node has one step, with the number of its Msgs.
3. The Execution ends when the runtime drops the last copy of its Msgs. A Msg that waits in a `delay` or a `join` Node keeps it open.

| Status | Meaning |
|---|---|
| `running` | a Msg of the Execution is in a Node or in a queue |
| `success` | it ended, and no Node gave an error |
| `error` | it ended, and a minimum of one Node gave an error, also when a `catch` Node got the error |
| `stopped` | a stop or a deploy stopped a Node before the end |

A Subflow, a `link call` Node and a `link out` Node do not start a new Execution. The Execution has the Flow of its Start Node.

These are the limits of the definition:

- A `function` Node that sends a Msg from `setTimeout` starts another Execution, because the runtime does not know the first Msg at that time. The timer of a `trigger` Node and of a batch does the same.
- A `join` Node that joins the Msgs of two Executions gives its output to one of them.
- A `status` or a `complete` Node can start an Execution.
- A Node that fails before it sends its first Msg makes no Execution.
- A Node that never says that it completed a Msg, such as `debug`, has a start time but no end time.
- A process that stops by a crash or a kill loses the Executions that run. It also loses those that the writer did not write.

### 3.2 What the History keeps

One Execution is one JSON line in `<userDir>/executions/executions.jsonl`. When this file has half of a limit, it becomes `executions.1.jsonl` and replaces the older one. The History thus keeps between a half and all of each limit.

| Data | Content |
|---|---|
| Execution | id, Flow, Start Node, start and end time, status, first error, id of the Execution that it repeats |
| Step of a Node | id, type, name, number of Msgs, start and end time, first error, `caught` |
| Start Msg | JSON, only for the start. The History never has the Msgs between the Nodes |

An error text has 1000 characters at most. The setting table is `[runtime.executions]` in `pnex-flow.toml`:

| Setting | Default | Effect |
|---|---|---|
| `enabled` | `false` | records the Executions |
| `flows` | `[]` | the ids of the Flows to record. An empty list records all of them |
| `max_count` | 1000 | Executions in the two files |
| `max_age` | 604800 | seconds (7 days) |
| `max_size` | 10485760 | bytes of the two files (10 MB) |
| `max_msg_size` | 65536 | bytes of a start Msg. Must be a quarter of `max_size` or less |
| `redact` | see below | the names of the properties that the History hides |

A wrong or unknown setting stops the start of the runtime. The Recorder needs a user directory and refuses `readOnly`. Two Engines cannot use the same directory: the second one does not start.

The Flows do not wait for the disk. One thread writes the lines. The memory keeps 1000 Executions and 16 MB of start Msgs at most, running or not yet written. The runtime does not record an Execution above these limits. It counts it in `dropped` and logs one warning. The Flow continues.

The writer does not call `fsync`. After a crash, the last line can be cut. The reader then ignores it, and the next start continues in the file.

### 3.3 Secrets and personal data

**Danger:** The start Msgs are on the disk in clear text and can hold personal data. Enable the History only when you need it, limit `flows`, and extend `redact`. Any user with `executions.read` can read them.

- `redact` hides the value of each property with one of its names, at each level. The comparison ignores the case, `-` and `_`. The default names are `password`, `passwd`, `pass`, `secret`, `clientSecret`, `token`, `accessToken`, `refreshToken`, `idToken`, `apiKey`, `privateKey`, `authorization`, `cookie` and `setCookie`.
- The History replaces each value of the Credentials of the Nodes, except a user name, in a start Msg and in an error text. It compares with the Credentials at the time of the write. It cannot recognise a changed form, such as Base64.
- `redact` compares names only. It does not find a secret in a text, such as a password in a URL or in an error message.
- On Unix the files have the mode `0600`.
- To delete the History, stop the runtime and delete the directory `executions`.

### 3.4 Run again

The runtime sends the recorded start Msg from the Start Node, in the Flow **as it is deployed now**. A corrected Flow thus gives another result. The Start Node itself does not run: for example, an `inject` Node does not calculate its properties again. The Msg keeps its `_msgid`.

**Caution:** All the effects happen again: requests, mails, writes to a database. The runtime never runs an Execution again without an order of the user.

The runtime refuses in these cases:

| Case | `code` |
|---|---|
| The Execution is not finished | `running` |
| The start Msg is not whole in the History (`blocked`) | `blocked` |
| The Start Node is not deployed, is disabled, has another type or has no Wire | `no_node` |
| The Flows are stopped | `stopped` |
| The Flow is not in `flows`, or the memory limit is reached | `not_recorded` |

| `blocked` | The start Msg |
|---|---|
| `size` | is larger than `max_msg_size`. The History does not have it |
| `type` | has a value that JSON cannot hold: a date, a regular expression, an `Error`, `NaN`, or the return path of a `link call` Node |
| `request` | had `msg.req` or `msg.res` |
| `redacted` | had a property of `redact` |
| `credential` | had a value of the Credentials |

An `http in` Node gives `msg.req` and `msg.res`, which are a connection that is over. The History shows the Execution without these two properties, and it cannot run again.

### 3.5 Automatic retry of a Node

The runtime has no setting for this, because the Node-RED Nodes do it: `catch`, a counter and `delay`. This Flow tries the Node `call` again three times, after 5 seconds each time:

```json
[
  {"id": "call", "type": "http request", "z": "f1", "method": "GET", "url": "https://example.com", "senderr": true, "wires": [["next"]]},
  {"id": "catch", "type": "catch", "z": "f1", "scope": ["call"], "wires": [["count"]]},
  {"id": "count", "type": "function", "z": "f1", "outputs": 1, "wires": [["wait"]],
   "func": "msg.tries = (msg.tries || 0) + 1; delete msg.error; return msg.tries <= 3 ? msg : null;"},
  {"id": "wait", "type": "delay", "z": "f1", "pauseType": "delay", "timeout": "5", "timeoutUnits": "seconds", "wires": [["call"]]}
]
```

All the tries are in one Execution. Its status is `error`, with `caught` on the Node, also when the last try succeeds.

### 3.6 Admin API

Node-RED does not have these routes. When the History is off or not in the build, they do not exist, and an `http in` Node can use their paths.

| Route | Permission | Answer |
|---|---|---|
| `GET /executions?flow=&status=&limit=` | `executions.read` | `{executions, dropped}`, the newest first, without steps and Msg. `limit` is 100 by default, 1000 at most |
| `GET /executions/{id}` | `executions.read` | one Execution, or HTTP 404 |
| `POST /executions/{id}/run` | `executions.write` | `{id}` of the new Execution, or HTTP 409 with `code` and `message` |

The origin check of `overview.md` §3.7 applies to the `POST` route. The list reads the two files at each request.

### 3.7 Cost

Laptop (Intel Core Ultra 7 255H, shared with other programs), one core, `bench/bench.py`, December 2026. The values are the medians of 5 Runs.

| Scenario of `performance.md` | Not in the build | Off | On |
|---|---|---|---|
| CPU for one Hop, `junction` (S2) | 0.31 µs | 0.35 µs | 0.71 µs |
| CPU for one Hop, `function` (S3) | 5.2 µs | 5.1 µs | 5.7 µs |
| CPU for one HTTP request, one Execution (S5) | 17.9 µs | 15.8 µs | 28.1 µs |
| Peak memory (S2, K = 10) | 32.6 MiB | 34.0 MiB | 59.6 MiB |
| Memory after S5 | 12.7 MiB | 14.6 MiB | 15.4 MiB |

- When the History is off, the CPU difference is smaller than the spread of the Runs. The code does one test for each Msg. The memory grows by 1 to 2 MiB.
- When it is on, one Hop costs about 0.4 to 0.6 µs more, and one Execution about 12 µs more. The peak memory grows by 27 MiB in S2, where each start Msg has 5,000 elements.
- S5 has about 35,000 requests each second. The disk thread shares the core with the Flows, so the Recorder can refuse a part of them (`dropped`).
- The binary grows by 0.74 MB (26.95 MB to 27.69 MB). For this size and this memory, the feature is not in the default build (D1).

## 4. Requirements

1. The Recorder must not add or change a property of a Msg.
2. All the Spec tests must pass with the Recorder on and off.
3. A Flow must not wait for the disk.
4. The memory, the number, the age and the size of the History must have a limit.
5. A value of the Credentials must not be in the History.
6. The Executions of two Engines in one process must not mix.
7. An Execution must run again only after an order of the user.
8. A start Msg that is not whole must not run again.
9. The App must work without the routes of §3.6.

## 5. Decisions

- **D49 An Execution follows the delivery token, never a property of a Msg** (`overview.md`).
- **D50 The History is an append-only file, off by default, with the start Msg only** (`overview.md`).

## 6. Interfaces

| Interface | Place |
|---|---|
| cargo feature | `executions`, in `full` |
| Recorder, files | `crates/core/src/runtime/executions/mod.rs` |
| Routes | `crates/core/src/runtime/executions/web.rs` |
| Page of the App | `ui/src/pages/executions.rs` |
| Rust tests | `cargo test -p pnex-flow-core --features executions --lib executions` |
| Test with the binary | `cargo test --features full --test executions` |

## 7. Remaining work

- Run again from the Node that failed. The History then needs the Msg at the input of each Node, with its cost and its personal data.
- A route and a button to delete the History.
- A deploy that changes a Credential while an Execution runs: the History does not recognise the old value.
