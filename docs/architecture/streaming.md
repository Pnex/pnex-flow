# Streaming

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Build features | `compatibility.md` §3.3 |
| MQTT Nodes | `compatibility.md` |

## 1. Summary

This doc gives the contract of the Kafka and NATS Nodes. Node-RED has no core Node for these protocols, so there is no Upstream behaviour to copy and no Spec test (D33). The Plug-in `node-plugins/pnex-flow-nodes-streaming` has the Nodes, their Editor files and their tests.

## 2. Concepts

- **Record**: one message of a Kafka topic, with its key, its headers and its offset.
- **Group**: Kafka consumers that share the partitions of a topic. Kafka keeps the offsets of the Group.
- **Core NATS**: messages on a subject, without storage.
- **JetStream**: the storage of NATS. A stream keeps the messages of its subjects.
- **Acknowledgement**: the answer of the server that says that it has the message.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    kafka[Kafka] --> kin[kafka in]
    nats[NATS] --> nin[nats in]
    kin -->|Msg| flow[Flow]
    nin -->|Msg| flow
    flow --> kout[kafka out]
    flow --> nout[nats out]
    kout --> kafka
    nout --> nats
    kout -->|no Acknowledgement| catch[catch]
    nout -->|no Acknowledgement| catch
```

## 3. Operation

### 3.1 Output Nodes

```mermaid
sequenceDiagram
    participant F as Flow
    participant N as kafka out
    participant K as Kafka
    F->>N: Msg 1
    N->>K: Record 1
    F->>N: Msg 2
    N->>K: Record 2
    K-->>N: Acknowledgement 1
    N-->>F: complete 1
    K-->>N: Acknowledgement 2
    N-->>F: complete 2
```

The Node sends the Msgs in their order. It does not wait for one Acknowledgement before it sends the next Msg. At most 1000 Msgs wait for their Acknowledgement, then the Node stops to read its input. A Msg completes when its Acknowledgement comes. If the server refuses it, the Msg goes to the `catch` Node.

The topic of the Node has priority over `msg.topic`. Thus a Flow that reads one topic and writes another one does not write to its source.

`kafka out` does not read `msg.partition`, because `kafka in` sets it for another topic. The key selects the partition.

### 3.2 Input Nodes

| Source | Delivery | Position |
|---|---|---|
| Kafka with a Group | at least once | saved in Kafka, at most one time each second, after the Flow took the Records |
| Kafka without a Group | from `offset` at each start | not saved |
| JetStream | at least once | one Acknowledgement for each Msg, after the Flow took it |
| Core NATS | at most once | none |

**Caution:** "The Flow took it" means that the Msg is in the input queue of the next Node. If the process stops at this moment, the Msg is lost.

**Caution:** With Core NATS, 8192 Msgs can wait for the Flow. After that, NATS drops the new Msgs, and the log says it. Use JetStream when each Msg is important.

After an error, an input Node connects again after 5 s. It reports an error one time, until the error changes.

## 4. Requirements

1. An unknown value of a closed list (`acks`, `compression`, `sasl`, `mode`, `deliver`, `offset`, `datatype`) must be a deploy error.
2. A Msg that the server did not acknowledge must give a Node error.
3. `nats out` must give a Node error when it is not connected. It must not keep the Msg in memory.
4. `kafka in` must not save the offset of a Record that the Flow did not take.
5. A Node must close in less than 15 s (`node_close_timeout`).
6. A PKCS#12 file or an encrypted key for Kafka must give `NotSupported`.
7. The Editor must show only the Node sets of the build.

## 5. Decisions

- **D33 Kafka and NATS Nodes of our own, in one Plug-in** (`overview.md`).

## 6. Interfaces

| Feature | Node set | Nodes | Client |
|---|---|---|---|
| `nodes_kafka` | `pnex-flow-nodes-streaming/kafka` | `kafka-broker`, `kafka in`, `kafka out` | `krafka`, exact version |
| `nodes_nats` | `pnex-flow-nodes-streaming/nats` | `nats-server`, `nats in`, `nats out` | `async-nats` |

| Node | Properties |
|---|---|
| `kafka-broker` | `brokers`, `clientid`, `sasl` (`none`, `plain`, `scram-sha-256`, `scram-sha-512`), `usetls`, `tls`. Credentials: `user`, `password` |
| `kafka in` | `broker`, `topic` (a list with commas), `group`, `offset` (`latest`, `earliest`), `datatype` |
| `kafka out` | `broker`, `topic`, `key`, `acks` (`all`, `1`, `0`), `compression` (`none`, `gzip`, `snappy`, `lz4`) |
| `nats-server` | `servers`, `auth` (`none`, `user`, `token`, `creds`), `usetls`, `tls`. Credentials: `user`, `password`, `token`, `creds` |
| `nats in` | `server`, `mode` (`core`, `jetstream`), `topic`, `queue`, `stream`, `durable`, `deliver` (`new`, `all`, `last`), `datatype` |
| `nats out` | `server`, `mode`, `topic` |

Kafka must have version 3.9 or later. NATS must have version 2.10 or later for JetStream.

The Kafka tests use the broker of `krafka`, in the test process. To use real servers:

```bash
docker run -d --rm -p 4222:4222 nats:2.12-alpine -js
PNEX_FLOW_TEST_NATS=127.0.0.1:4222 PNEX_FLOW_TEST_KAFKA=127.0.0.1:9092 \
  cargo test -p pnex-flow-nodes-streaming
```

Without `PNEX_FLOW_TEST_NATS`, the tests that need a NATS server do nothing.

## 7. Remaining work

- Run the NATS tests in CI with a NATS server.
- Test SASL, TLS and the NATS logins against real servers.

Open choice for the user: the next protocols (Redis Streams, AMQP for RabbitMQ, Pulsar).
