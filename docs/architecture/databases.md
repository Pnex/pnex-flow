# Databases and mail

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Build features | `compatibility.md` §3.3 |
| Lots of the Connectors | `connectors.md` §3.8 |

## 1. Summary

This doc gives the contract of the PostgreSQL, MySQL, Redis, MongoDB and mail Nodes. Node-RED has no core Node for these servers, so there is no Upstream behaviour to copy and no Spec test (D41). The Plug-in `node-plugins/pnex-flow-nodes-data` has the Nodes, their Editor files and their tests.

## 2. Concepts

- **Server Node**: the configuration Node with the address, the TLS options and the Credentials of one server.
- **Operation Node**: a Node that does one operation on the server for each Msg: `postgres`, `mysql`, `redis`, `mongodb`, `mail out`.
- **Input Node**: a Node that gives a Msg when the server has something new: `redis in`, `mail in`.
- **Parameter**: a value of a Msg that goes to the server next to the text of the operation, and never in this text.
- **Row**: one row of an SQL result, or one document of MongoDB.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    flow[Flow] -->|Parameters| op[Operation Node]
    op -->|text and Parameters| server[(Server)]
    server -->|Rows| op
    op -->|Msg| next[next Node]
    op -->|error| catch[catch]
    push[(Redis, IMAP)] --> input[Input Node]
    input -->|Msg| next
```

## 3. Operation

### 3.1 Operation Nodes

```mermaid
sequenceDiagram
    participant F as Flow
    participant N as Operation Node
    participant S as Server
    N->>S: connect at the start
    F->>N: Msg
    opt idle for more than 1 s
        N->>S: check the connection
    end
    N->>S: text of the Node, Parameters of the Msg
    S-->>N: result
    N-->>F: Msg with the result, then complete
    Note over N,S: after an error, the Node does not send the operation again
```

Each Operation Node has one connection of its own and does one operation at a time (D42). The `mongodb` Nodes of one server share the connection pool of the driver. `mail out` opens one connection for each mail.

The text of the operation (SQL, Redis command, MongoDB collection) comes from the Node only. The values come from the typed property `params`. Its default is `msg.params`, and `msg.payload` for `mongodb`. A property that does not exist in the Msg means "no Parameters".

`timeout` is the longest time that the Node waits for one answer of the server. The default is 30 s, and `0` means no limit. After this time, the Msg goes to the `catch` Node. The Node also stops the operation in PostgreSQL and MySQL, and MongoDB stops it by its own limit.

**Caution:** After a timeout or a lost connection, the server can have done the operation. If a Flow sends the Msg again, make the operation safe to repeat.

**Caution:** Do not use `BEGIN` or `START TRANSACTION` in a Node. Another Node has another connection, so it is not in this transaction. To change more than one table, use one statement, a `DO` block or a procedure.

### 3.2 Connections

| Event | Behaviour |
|---|---|
| start | the Node connects. The status shows `connecting`, then `connected` |
| no Msg | the Node checks the connection each 10 s (`mail out`: each 5 min) |
| connection lost | the status shows `disconnected`. The Node tries again each 5 s |
| Msg without a connection | the Node tries one time to connect, then the Msg goes to the `catch` Node |
| stop | the operation has 8 s to end, then the Node cancels it and closes the connection |

A Node reports a connection error one time, until the error changes or the connection comes back.

### 3.3 Large results

| `output` | `rows` | Behaviour |
|---|---|---|
| `all` | limit, default 10000 | one Msg with all the Rows. A result with more Rows is an error |
| `batch` | group, default 1000 | one Msg for each group. The Node reads the next group when the Flow took the last one |

At most `rows` Rows are in the memory of the Node. The limit counts Rows and not bytes, so a large column needs a small `rows`. An empty result gives one Msg with an empty array.

With `batch`, `msg.parts` has `id`, `type`, `len`, `index`, and `count` on the last Msg. A `join` Node can put the groups together. If an error comes after the first group, the Flow already has some groups.

`redis` keeps the whole reply in memory. For a large key, use `LRANGE` with limits, `SCAN` or `HSCAN`.

### 3.4 SQL

`postgres` uses `$1`, `$2`. `mysql` uses `?`. The server prepares the statement and refuses a text with more than one statement.

`msg.payload` is the array of Rows. `msg.rowCount` is the number of Rows, or the number of changed Rows. `mysql` also sets `msg.insertId` when the server made an `AUTO_INCREMENT` value.

| SQL type | Value |
|---|---|
| integer | number. A string when it is larger than 2^53 - 1 |
| `numeric`, `DECIMAL` | string, with all its digits |
| `boolean` | boolean. MySQL gives `BOOL` as a number |
| `timestamptz`, MySQL `TIMESTAMP` | Date, in milliseconds |
| `timestamp`, `DATETIME`, `date`, `time` | string, because they have no time zone |
| `json`, `jsonb`, MySQL `JSON` | the parsed value. MariaDB has no JSON type and gives a string |
| `bytea`, `BLOB`, `BINARY`, `BIT` | Buffer |
| PostgreSQL array | array |
| another PostgreSQL type, for example `interval` | error before the statement runs. Use a cast to `text` |

A Parameter can be null, a boolean, a number, a string, a Date or a Buffer. An object goes as JSON. An array goes as a PostgreSQL array when the statement expects one, else as JSON. A string Parameter can give a value of all types, for example a large integer.

Two columns with one name are an error before the statement runs. Give one of them a new name with `AS`.

The MySQL session uses UTC. The server cannot prepare some statements, for example `CREATE PROCEDURE`: the Node gives the error of the server. A procedure that gives more than one result set is an error.

### 3.5 Redis

The Nodes need Redis 6 or Valkey, because they use RESP3. `command` has the fixed words, for example `OBJECT ENCODING`. Each Parameter is one more argument. An object goes as JSON. Null is an error.

`datatype` gives the type of the bytes: `utf8` (a Buffer when the bytes are not UTF-8), `json` or `buffer`. A map gives an object. A missing key gives null.

The commands that change the state of the connection give `NotSupported` at deploy: `SELECT`, `AUTH`, `MULTI`, `WATCH`, `SUBSCRIBE`, `MONITOR` and similar commands.

`redis in` receives the messages of channels, or of patterns with `mode` = `pattern`. `msg.topic` is the channel.

**Caution:** Pub/Sub delivers a message at most one time. The messages that come during a lost connection are lost. When 8192 messages wait for the Flow, the Node drops the new ones and the log says it.

### 3.6 MongoDB

| `operation` | Parameters | Result |
|---|---|---|
| `find` | `filter`, `projection`, `sort`, `skip`, `limit` | Rows, `msg.rowCount` |
| `aggregate` | `pipeline` | Rows, `msg.rowCount` |
| `insertMany` | `documents` | `insertedCount`, `insertedIds` |
| `updateOne`, `updateMany` | `filter`, `update`, `upsert` | `matchedCount`, `modifiedCount`, `upsertedId` |
| `deleteOne`, `deleteMany` | `filter` | `deletedCount` |

An unknown Parameter is an error. A change without `filter` is an error: to change all the documents, give `{}`.

Date and Buffer values keep their type. The other types that JSON does not have are Extended JSON objects in both directions: `{"$oid": "..."}`, `{"$numberDecimal": "..."}`, `{"$numberLong": "..."}`.

**Danger:** Do not put an object from outside in a filter. An object can be an operator: `{"$ne": null}` as a password selects each user. Make the filter in the Node with JSONata and `$eq`:

```json
{"filter": {"user": {"$eq": payload.user}}}
```

With `$eq`, the server compares the object as a value. The operators that run JavaScript (`$where`, `$function`, `$accumulator`) give `NotSupported`.

### 3.7 Send a mail

`mail out` sends one mail for each Msg. A Msg completes when the server took the mail for all the recipients. If the server refuses one recipient, it gets no mail and the Msg goes to the `catch` Node.

| Property | Content |
|---|---|
| `from`, `to` of the Node | they have priority over `msg.from` and `msg.to` |
| `msg.cc`, `msg.bcc`, `msg.replyTo` | a string with commas, or an array of strings |
| `msg.topic` | subject, one line |
| `msg.payload` | text. An object goes as JSON. A Buffer is an error |
| `msg.html` | HTML text, next to the text |
| `msg.attachments` | array of `filename`, `content` (Buffer or string), `contentType` |

A line break in an address or in the subject is an error, so a value cannot add a header.

### 3.8 Read the mails

```mermaid
sequenceDiagram
    participant S as IMAP server
    participant N as mail in
    participant F as Flow
    N->>S: search the mails without \Seen
    S-->>N: list
    loop each mail
        N->>S: read the mail, without a change of its flags
        S-->>N: mail
        N->>F: Msg
        N->>S: set \Seen
    end
    N->>S: IDLE, until a new mail or the interval
```

- A mail is **read** when it has the flag `\Seen` on the server. The Node keeps no other state, so a restart loses no mail.
- The Node sets `\Seen` after the Flow took the Msg. A mail that comes while the Node is stopped waits on the server.
- If the connection fails before the server confirms `\Seen`, the Node sets the flag after the next connection. It does not give the mail again.
- If the process stops between the Msg and the flag, the mail comes two times. Use `msg.messageId` to find it.
- A mail that a person opens before the Node reads it does not come. Use a mailbox for the Flow only.

**Caution:** "The Flow took it" means that the Msg is in the input queue of the next Node. If the process stops at this moment, the Msg is lost.

A mail that is larger than `maxsize` (default 25 MB) gives one error and stays unread. The Node reads one mail at a time, so this is also the limit of its memory for the raw mail.

`interval` is the time between two searches (default 60 s, maximum 29 min). When the server supports `IDLE`, a new mail comes at once.

The Msg has `topic`, `payload` (text), `html`, `from`, `to`, `cc` (arrays of `name` and `address`), `date`, `messageId`, `uid` and `attachments` (`filename`, `contentType`, `contentId`, `content`).

**Caution:** The sender of a mail is not proof of its identity. Do not start an important action only because of `msg.from`.

### 3.9 TLS

The Nodes use the `tls-config` Node. Without one, the public certification authorities apply. For mail, `security` is `tls`, `starttls` or `none`. With `starttls`, a server that does not offer it is an error: the Node never continues without protection.

**Danger:** With `security` = `none`, or without TLS, the network can read the password and the data. Use this only on a local network that you trust.

| Option of `tls-config` | PostgreSQL, IMAP | MySQL, SMTP | Redis, MongoDB |
|---|---|---|---|
| CA, certificate and key in PEM | yes | yes | yes |
| server name | yes | yes | `NotSupported` |
| PKCS#12, encrypted key, ALPN | as `tls-config` | `NotSupported` | `NotSupported` |

The driver of MongoDB reads the certificates from files only. The Node writes them in temporary files that only its user can read, and removes them when the client is made.

## 4. Requirements

1. A value of a Msg must never be in the text of an SQL statement or in the words of a Redis command.
2. An unknown value of a closed list, a bad number or a missing server must be a deploy error.
3. An operation that failed must give a Node error with the original Msg. The Node must not send it again.
4. After a restart of its server, a Node must work again without a deploy.
5. The Node must keep at most `rows` Rows in memory.
6. A Node must close in less than 15 s (`node_close_timeout`).
7. `mail in` must not set `\Seen` on a mail that the Flow did not take.
8. The passwords must be in `flows_cred.json` (D15).
9. The Editor must show only the Node sets of the build.

## 5. Decisions

- **D41 Database and mail Nodes of our own, in one Plug-in** (`overview.md`).
- **D42 One connection for each Operation Node, and no second attempt** (`overview.md`).

## 6. Interfaces

| Feature | Node set | Nodes | Client | License |
|---|---|---|---|---|
| `nodes_postgres` | `pnex-flow-nodes-data/postgres` | `postgres-server`, `postgres` | `tokio-postgres` | MIT or Apache-2.0 |
| `nodes_mysql` | `pnex-flow-nodes-data/mysql` | `mysql-server`, `mysql` | `mysql_async` | MIT or Apache-2.0 |
| `nodes_redis` | `pnex-flow-nodes-data/redis` | `redis-server`, `redis`, `redis in` | `redis` | BSD-3-Clause |
| `nodes_mongodb` | `pnex-flow-nodes-data/mongodb` | `mongodb-server`, `mongodb` | `mongodb` | Apache-2.0 |
| `nodes_mail` | `pnex-flow-nodes-data/mail` | `smtp-server`, `mail out`, `imap-server`, `mail in` | `lettre`, `async-imap`, `mail-parser` | MIT, MIT or Apache-2.0, Apache-2.0 or MIT |

| Node | Properties |
|---|---|
| `postgres-server`, `mysql-server` | `host`, `port`, `database`, `usetls`, `tls` |
| `redis-server` | `host`, `port`, `database` (number), `usetls`, `tls` |
| `mongodb-server` | `host` (a list with commas), `port`, `replicaset`, `database`, `authsource`, `usetls`, `tls` |
| `smtp-server`, `imap-server` | `host`, `port`, `security` (`tls`, `starttls`, `none`), `tls` |
| `postgres`, `mysql` | `server`, `query`, `params`, `paramsType`, `output` (`all`, `batch`), `rows`, `timeout` |
| `redis` | `server`, `command`, `params`, `paramsType`, `datatype` (`utf8`, `json`, `buffer`), `timeout` |
| `redis in` | `server`, `mode` (`channel`, `pattern`), `topic` (a list with commas), `datatype` |
| `mongodb` | `server`, `collection`, `operation`, `params`, `paramsType`, `output`, `rows`, `timeout` |
| `mail out` | `server`, `from`, `to`, `timeout` |
| `mail in` | `server`, `mailbox`, `interval`, `maxsize` |

Each Server Node has the Credentials `user` and `password`.

The property names of the Msg for mail (`topic`, `payload`, `html`, `cc`, `bcc`, `attachments`) are those of `node-red-node-email` (Apache-2.0). Its code is not in this Plug-in.

The tests use real servers in Docker. Without the environment variables, the tests that need a server do nothing and say it.

```bash
node-plugins/pnex-flow-nodes-data/tests/servers.sh up
. target/pnex-c2/env
cargo test -p pnex-flow-nodes-data
node-plugins/pnex-flow-nodes-data/tests/servers.sh down
```

The tests run with PostgreSQL 18, MySQL 8.4, MariaDB 11.8, Redis 8, MongoDB 8, Dovecot 2.4 and Mailpit. CI runs them in the Linux job.

## 7. Remaining work

- OAuth2 login (`XOAUTH2`) for Gmail and Microsoft 365. Today these servers need an application password, or do not work.
- `mongodb+srv` addresses. They need a DNS client.
- The benchmark of the lot C2 (`connectors.md` §3.8).

Open choices for the user: `LISTEN` of PostgreSQL, Redis Streams, change streams of MongoDB, and an action on a mail that was read (move or delete).
