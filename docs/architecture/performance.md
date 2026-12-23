# Performance

| Topic | Doc |
|---|---|
| Lexicon, message path | `overview.md` §2, §3.2 |
| Build features | `compatibility.md` §3.3 |
| Results | `docs/journal/2026-12-15-benchmark-lot1.md`, `docs/journal/2026-12-16-benchmark-one-thread.md`, `docs/journal/2026-12-16-benchmark-lot2.md`, `docs/journal/2026-12-23-benchmark-5.0.12.md`, `docs/journal/2026-12-23-benchmark-connectors.md` |
| Raw results | `bench/results/` |

## 1. Summary

This doc says what we measure to compare PNeX Flow with Node-RED, how, and in which order. Two scripts run the Scenarios of §3.2. `bench/bench.py` does lots 1 and 2. `bench/stream.py` does lot 3, but not S11 and S12. §3.6 gives the main results and their limits. A public page must give the machine and the journal record with each number that it shows.

The benchmarks answer three questions:

1. Does PNeX Flow stay in the small memory budget of D1?
2. Where is PNeX Flow slower than Node-RED?
3. Which part of the runtime do we optimise first?

## 2. Concepts

- **Scenario**: one `flows.json` and one load. The two runtimes get the same file and the same load.
- **Run**: all the repetitions of a set of Scenarios, on one machine, for one commit.
- **Hop**: one Msg that goes through one Wire and one Node.
- **Closed load**: a client sends the next request after the response. It gives the maximum throughput.
- **Open load**: a client sends at a fixed rate and does not wait. It gives a correct latency.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    flows[Scenario flows.json] --> pnex[PNeX Flow]
    flows --> red[Node-RED, Upstream]
    load[Load generator] --> pnex
    load --> red
    pnex --> probe[Probe: /proc, latency]
    red --> probe
    probe --> record[Journal record]
    record --> priority[Optimisation order]
```

## 3. Operation

### 3.1 Metrics

| Metric | Unit | Source |
|---|---|---|
| Throughput | req/s or Msg/s | load generator |
| Latency | ms: p50, p95, p99, max | load generator, Open load |
| Memory at rest | MiB of PSS, after 30 s of rest (two times `--rest`) | `/proc/<pid>/smaps_rollup` |
| Peak memory | MiB, `VmHWM` | `/proc/<pid>/status` |
| CPU cost | CPU µs for each request or Hop | `utime` + `stime` of `/proc/<pid>/stat` |
| CPU at rest | % of one core, during the last 15 s of the rest | `/proc/<pid>/stat` |
| Start time | ms, from `exec` to the first HTTP 200 | probe |
| Disk size | MiB: the binary, or Node.js + `node_modules` | `du` |
| Threads | count | `/proc/<pid>/status` |
| Errors | count: lost Msgs, HTTP errors | load generator |

CPU cost is the most important speed metric. Node-RED runs the Flows on one thread, and PNeX Flow uses all the cores. Throughput alone hides this difference.

### 3.2 Scenarios

The load enters by HTTP in all the Scenarios of lots 1 and 2, without S9. Thus the Flow needs no probe Node, and the same file runs on the two runtimes.

To count Hops without the cost of HTTP, one request carries an array of N elements. The Flow is `http in` → `split` → K Nodes under test → `join` → `http response`. A `change` Node before `split` deletes `msg.req`. If it does not, each Msg carries the request body. The `keep-req` variant of S2 measures that case.

The difference between the times for K = 0 and K = 10, divided by 10 × N, is the cost of one Hop.

| Lot | Id | Scenario | Question |
|---|---|---|---|
| 1 | S1 | Start and rest: empty Flow, then 100 and 1000 `change` Nodes | Base memory, memory for each Node, start time |
| 1 | S2 | `split` → K `junction` or `change` Nodes → `join` | Cost of one Hop |
| 1 | S3 | As S2 with `function` Nodes: `return msg`, a small change, a CPU loop | Cost of the JavaScript bridge, QuickJS against V8 |
| 1 | S4 | 1, 10 and 100 `function` Nodes at rest | Memory and threads for each `function` Node |
| 1 | S5 | `http in` → `http response`, with 1, 10 and 100 connections | req/s, latency |
| 2 | S6 | As S2 with `switch`, `change` (JSONata), `template` and `json` | Cost of each common Node |
| 2 | S7 | One output to 1, 4 and 16 Wires, payload of 100 B and 10 KB | Cost of the Msg clones |
| 2 | S8 | Context read and write: `memory`, then `localfilesystem` | Cost of the stores |
| 3 | S9 | HTTP and MQTT QoS 1 at 150 % of the maximum rate, then at 50 % | Back-pressure: memory, errors, recovery |
| 3 | S5 | As lot 1 with up to 10,000 connections, and with bodies up to 1 MB | Scale |
| 3 | S10 | `mqtt in` → `change` → `mqtt out`, QoS 0, 1 and 2 | Msg/s on the main protocol of edge devices |
| 3 | S11 | TCP, UDP and WebSocket echo | Msg/s, latency |
| 3 | S12 | Deploy of 1000 Nodes: full, then one changed Node | Deploy time |
| 3 | S13 | The Flow of S10 at a fixed rate for `--soak` minutes | Memory leak, latency drift |
| 3 | S14 | `kafka in` → `change` → `kafka out`, on Apache Kafka and on Nisshi | Msg/s, latency |
| 3 | S15 | `nats in` → `change` → `nats out`, core and JetStream | Msg/s, latency |
| 3 | S16 | The broker restarts in the middle of an Open load | Lost, duplicate and reordered Msgs |
| 3 | S17 | An industrial fleet: 20 sites with one Flow each, 3,000 vehicles, 100,000 devices. `in` → `json` → `switch` → `function` → `change` → `json` → `out` | The largest load that one process follows, in steps |

Node-RED has no core Node for Kafka and NATS. Thus S14, S15 and these parts of S16 have PNeX Flow only.

In lot 3, `bench/load` numbers each message and finds the lost, duplicate and reordered ones. The runtime, the broker and the load generator each have four cores. The `broker` rows have no Flow: they give the limit of the broker and of the load generator. A result near that limit does not measure the runtime.

The normal load (x1) of S17 is an assumption, not field data: 13,200 messages each second, 47 MB/s.

| Source | Messages each second | Size |
|---|---|---|
| 100,000 devices, one message each 10 s | 10,000 | 0.2 to 4 KB |
| 3,000 vehicles, one message each second | 3,000 | 2 to 8 KB |
| 20 sites, 10 batches each second | 200 | 20 to 200 KB |

A step is `held` when no message is lost and the p99 latency is 1 s maximum. After the first step that is not held, the load goes back to the first step. The load has one connection for each site, with a different topic for each source.

Know these limits when you read the results:

- In S10 the broker is `rumqttd`, because Mosquitto uses one core and is slower than the runtimes. `rumqttd` gets an address without delayed ACK (`bench/stream.py`). S16 uses Mosquitto.

- Nisshi 0.9.0 answers a fetch in steps of approximately 250 ms. Its rows show that the Nodes are compatible, not their speed.
- In S16 with MQTT, the broker drops the messages that arrive before the Flow subscribes again. The loss is then a property of the reconnection period.
- In S16 with JetStream, `unconfirmed` counts the messages that the broker did not confirm to the load generator. Only `lost` above `unconfirmed` is a loss of the Flow. The maximum latency includes the recovery of the load generator.

### 3.3 Rules for a fair comparison

1. Build PNeX Flow with `cargo build --release`. Do not measure a `debug` build.
2. Use the Upstream of `3rd-party/node-red` for Node-RED, with `NODE_ENV=production`.
3. Record the version of Node.js. Its V8 engine changes the result of S3.
4. Remove the Editor on the two sides: `run --headless`, and `httpAdminRoot: false`. Measure S1 again with the Editor.
5. Set the same log level and the same Context store on the two sides.
6. Measure on one core first (`taskset`), then on all the cores. Put the load generator on other cores.
7. Before the measurement, send the load for some seconds (`--warmup`). This lets V8 compile the hot code.
8. Do each measurement 5 times. Alternate the two runtimes. Record the median, the minimum and the maximum.
9. Check that the responses of the two runtimes are equal. If they are not, the Scenario is not valid.
10. Do not build during a Run. The build uses the CPU, and `build.rs` runs `npm ci` in `3rd-party/node-red`.
11. Keep the memory limit of the script (`--memory-max`, 4 GB). A runtime that uses too much memory must not stop the other programs of the machine.

**Caution:** Do not use the results of a laptop to make a promise about edge hardware. The frequency changes with the temperature, and the memory is faster. Use a laptop to compare two commits or to find a hot path.

### 3.4 Suspected costs

The first two points apply with more than one thread (D30). A Run must confirm each suspect before we change the code.

| Suspect | Code | Scenario |
|---|---|---|
| A Msg that goes to another thread wakes it. On more than one core, this can cost more CPU than the work of the Node | D4, `function/mod.rs` `run` | S2, S3, S5, one core against four |
| With more than one thread, each `function` Node has its own OS thread. It always has its own QuickJS runtime | `function/mod.rs` `run`, `run_js` | S4 |
| Each call of a `function` Node converts the Msg to JavaScript, then back. A large value is converted only when the script reads it | `function/mod.rs` `run_js`, `model/variant/js_lazy.rs` | S3, S6 |
| A `function` Node that reads the Context starts more threads (16 to 20 in the Run). The probable cause is `block_in_place`. The Context read no longer uses it when only the tokio budget is spent: measure again | `utils/async_util.rs` | S8 |
| QuickJS is an interpreter, V8 compiles the hot code | D6 | S3, CPU loop |
| All the JSONata evaluations take one global lock to get the parsed expression | `jsonata/mod.rs` `parse_expression` | S6, all the cores |
| Each Wire after the first one gets a copy of the Msg. The objects are shared until one side changes them | `model/msg.rs` `fan_copies` | S7 |

Upstream also clones the Msg for each Wire after the first one. S7 thus compares the cost of the two clones, not their number.

### 3.5 From a result to a priority

```mermaid
---
config:
  layout: elk
---
flowchart TD
    result[Result of a Scenario] --> mem{Memory above the target?}
    mem -->|yes| p1[Priority 1]
    mem -->|no| slow{CPU cost above Node-RED?}
    slow -->|yes, common Node| p2[Priority 2]
    slow -->|yes, rare Node| p3[Priority 3]
    slow -->|no| stop[No work]
    p1 --> profile[Profile, change, measure again]
    p2 --> profile
    p3 --> profile
```

1. Memory is first, because it is the promise of D1.
2. A Scenario where PNeX Flow uses more CPU than Node-RED is second. The common Nodes are `function`, `change`, `switch`, `http` and `mqtt`.
3. Before you change the code, find the hot path with `perf`. Use a build with the symbols (`CARGO_PROFILE_RELEASE_STRIP=false`).
4. If a change does not improve its Scenario by more than the spread of the 5 measurements, do not merge it.

### 3.6 Main results

VM, AMD EPYC 9555P, one core for the runtime. PNeX Flow has its default configuration: one thread.

| Metric | Node-RED 5.0.12 | PNeX Flow |
|---|---|---|
| HTTP, 100 connections, req/s | 51,100 | 102,300 |
| CPU µs for each request | 19.6 | 9.8 |
| CPU µs for each Hop, `change` | 1.05 | 0.47 |
| CPU µs for each Hop, `switch` | 1.04 | 0.77 |
| CPU µs for each Hop, `template` | 2.83 | 0.80 |
| CPU µs for each Hop, `function` with `return msg` | 6.92 | 3.91 |
| CPU µs for each Hop, `function` with a loop of 100,000 | 923 | **1399** |
| CPU µs for each Hop, Context in `memory` | 1.96 | 1.91 |
| Peak memory with 100 connections, MiB | 317 | 18 |
| Memory at rest, 100 `function` Nodes, MiB | 162 | 53 |

These values are the medians of 5 repetitions, or of 3 for the memory at rest. `docs/journal/2026-12-23-benchmark-5.0.12.md` gives all the results and their limits.

- PNeX Flow loses when a script computes for a long time: V8 compiles the code, QuickJS does not (D32).
- With four cores, `--threads 4` gives more req/s, but it uses more CPU for each request than Node-RED. `docs/journal/2026-12-16-benchmark-one-thread.md` gives these preliminary values.
- There is no measurement on an edge device yet.

Lot 3 ran on a VM (AMD EPYC 7543, four cores for the runtime). PNeX Flow has one thread.

| Metric | Node-RED 5.0.10 | PNeX Flow |
|---|---|---|
| HTTP, 100 connections, req/s | 12,800 | 32,700 |
| MQTT QoS 1, 100 B, msg/s | 28,400 | 61,000 |
| MQTT QoS 1, peak memory, MiB | 224 | 19 |
| HTTP, 10,000 connections, p99 in ms | 975 | **3,688** |
| S17 with MQTT, maximum msg/s | 4,790 | **3,420** |

PNeX Flow loses on JSON work and with many HTTP connections. `docs/journal/2026-12-17-benchmark-lot3.md` gives all the results.

These S17 values are from before the corrections of `docs/journal/2026-12-17-json-cost.md`. On a laptop, one thread now has the same CPU cost as Node-RED, and four threads follow a larger load.

## 4. Requirements

1. The two runtimes must get the same `flows.json` and the same load.
2. A journal record must give the commit, the machine, the kernel, the Node.js version, the commands and the raw results.
3. A record must also give the Scenarios where PNeX Flow loses.
4. An optimisation must keep the Spec tests green.
5. An optimisation must give its effect on the binary size and on the memory (D1).

## 5. Interfaces

Run all the Scenarios of the script, then print the summary:

```bash
cargo build --release -p pnex-flow-app
python3 bench/bench.py --pnex t1=target/release/pnex-flow \
  --pnex t4='target/release/pnex-flow --threads 4' --out raw.jsonl
python3 bench/bench.py --report raw.jsonl
```

Run lot 3 on a VM with Ubuntu 24.04, x86-64 and 12 vCPU. The Run continues when the SSH connection closes:

```bash
bench/vm.sh start root@<ip>                                  # all the Scenarios, without S13
bench/vm.sh start root@<ip> --only S13 --soak 1440           # 24 h for each runtime
bench/vm.sh log root@<ip>
bench/vm.sh fetch root@<ip>
```

| Tool | Use |
|---|---|
| `bench/stream.py` | lot 3: starts the brokers in Docker, the runtimes and the load |
| `bench/load/` | load generator for HTTP, MQTT, Kafka and NATS |
| `bench/vm.sh` | sends the sources to a VM, builds, runs, gets the results |
| `bench/bench.py` | starts the runtimes, sends the load, reads `/proc`, writes one JSON line for each measurement |
| `bench/open-load.k6.js` | the Open load of S5 |
| `ab` | Closed load of S5 |
| `k6` | Open load, percentiles |
| `/proc` | memory, CPU, threads |
| `perf` | profile of the hot path |

## 6. Remaining work

In this order:

1. Find why a `function` Node that reads the Context starts more threads.
2. Decrease the cost of JSON work (S17) again: a Msg is built two times, as a `Variant` and as a JavaScript object.
3. Find why some HTTP connections wait much longer than others with 1000 connections or more. The requests wait in the socket of the runtime.
4. Study the input queue of `mqtt in`, which has no limit (D27). During S9, the memory increases and the throughput decreases.
5. Add S11 and S12 to a script.
6. Compare the cost of the Context (S8) in two versions of PNeX Flow on one machine. The last Run shows a smaller advantage than before.
7. Do the Run again with four cores, then on the reference device.

Open choices for the user:

- The reference device (for example a Raspberry Pi or the PNeX board), and its memory.
- The targets: memory at rest, start time, req/s on the reference device.
- The Node.js version of the comparison. Proposal: the active LTS.
