# Benchmark of lot 3 on a VM, 2026-12-17

## 1. Summary

This record is the baseline for the streaming work. It compares Node-RED and PNeX Flow with one thread (`t1`) and four threads (`t4`).

- **PNeX Flow is 2.2 to 3.2 times faster than Node-RED with small messages**: HTTP with 100 connections, MQTT QoS 1 and 2. Its peak memory is 12 to 16 times lower in these cases.
- **PNeX Flow with one thread loses on JSON work (S17).** It follows 3,420 msg/s, against 4,790 for Node-RED. Its p99 latency at the normal step is 192 ms, against 36 ms.
- **Four threads scale badly on JSON work.** With MQTT, `t4` uses 3.7 cores for 5,350 msg/s.
- **No runtime holds the normal load of S17 in one process.** The best result is half of it: `t4` with Kafka and NATS.
- An MQTT overload loses no message, but the messages wait in memory. A NATS overload loses messages.

## 2. Conditions

| Item | Value |
|---|---|
| Machine | Scaleway VM, AMD EPYC 7543, 12 dedicated vCPU, 23 GiB |
| System | Ubuntu 24.04, Linux 6.8.0-147-generic |
| Node-RED | 5.0.10, Node.js v26.14.0 |
| Cores | runtime 0-3, broker 4-7, load generator 8-11 |
| Brokers | `rumqttd`, Mosquitto 2.0.22, Apache Kafka 4.1.0, Nisshi 0.9.0, NATS 2.12 |

| Raw data, in `bench/results/` | Scenarios | Measurements | Repetitions | Code |
|---|---|---|---|---|
| `vm-lot3/` | S5, S9, S10, S14, S15, S16 | 605, no failure | 5 | `34cc3d1` and the larger batches of `2259687` |
| `vm-lot4/` | S17 | 21, no failure | 3 | `206870d` |
| `vm-lot3-overload/` | S9 with MQTT, again | 9, no failure | 3 | `206870d` |

```bash
bench/vm.sh start root@<ip>
bench/vm.sh start root@<ip> --only S17 --repeat 3
bench/vm.sh start root@<ip> --only S9 --match mqtt --repeat 3
python3 bench/stream.py --report bench/results/vm-lot3/stream.jsonl
```

The tables give the medians. The last command also prints the minimum and the maximum.

## 3. Results

### Maximum rate, messages or requests each second

| Load | Node-RED | `t1` | `t4` |
|---|---|---|---|
| HTTP, 100 connections, 100 B | 12,800 | 32,700 | 41,100 |
| HTTP, 100 connections, 10 KB | 10,800 | 25,400 | 34,100 |
| HTTP, 20 connections, 1 MB | 416 | 527 | 1,354 |
| MQTT QoS 0, 100 B | 58,400 | 68,300 | 73,300 |
| MQTT QoS 1, 100 B | 28,400 | 61,000 | 63,400 |
| MQTT QoS 2, 100 B | 15,400 | 48,900 | 47,800 |
| MQTT QoS 1, 10 KB | 10,200 | 10,300 | 10,100 |
| Kafka, 100 B | - | 139,500 | 90,800 |
| Kafka, 10 KB | - | 19,200 | 18,700 |
| NATS, 100 B | - | 262,500 | 438,900 |
| NATS, 10 KB | - | 61,600 | 56,800 |
| JetStream, 100 B | - | 32,800 | 31,200 |

Peak memory with MQTT QoS 1 and 100 B is 224 MiB for Node-RED and 19 MiB for `t1`. No message was lost, duplicated or reordered in S5, S10, S14 and S15.

### Many HTTP connections, p99 latency in ms

| Connections | Node-RED | `t1` | `t4` |
|---|---|---|---|
| 1,000 | 86 | **178** | 30 |
| 10,000 | 975 | **3,688** | 311 |

### Industrial fleet (S17)

Step x0.25 is 3,300 msg/s, x0.5 is 6,600 msg/s and x1 is 13,200 msg/s.

| Broker | Runtime | Held step | p99 at x0.25, ms | Cores at x0.25 | Rate at the first step not held | Memory at this step, MiB |
|---|---|---|---|---|---|---|
| MQTT | Node-RED | x0.25 | 36 | 0.55 | 4,790 at x0.5 | 1,051 |
| MQTT | `t1` | x0.25 | 192 | 0.69 | 3,420 at x0.5 | 1,177 |
| MQTT | `t4` | x0.25 | 84 | 1.78 | 5,350 at x0.5 | 292 |
| Kafka | `t1` | x0.25 | 214 | 0.84 | 4,130 at x0.5 | 121 |
| Kafka | `t4` | x0.5 | 107 | 2.25 | 5,810 at x1 | 262 |
| NATS | `t1` | x0.25 | 183 | 0.66 | 2,870 at x0.5 | 755 |
| NATS | `t4` | x0.5 | 41 | 1.57 | 5,470 at x1 | 1,207 |

At x0.25 with MQTT, PNeX Flow uses 89 MiB, against 404 MiB for Node-RED. All the runtimes return to the latency of the first step after the overload. Only NATS loses messages: approximately 103,000 of 396,000 at x1, because its subscription has a limit of 8,192 messages.

### MQTT QoS 1 overload (S9)

| Metric | Node-RED | `t1` | `t4` |
|---|---|---|---|
| Maximum rate | 28,600 | 61,100 | 62,500 |
| Rate at 150 % | 29,700 | 48,500 | 48,800 |
| Lost at 150 % | 0 | 0 | 0 |
| Maximum memory, MiB | 228 | 435 | 454 |
| p99 at 50 %, after the overload, ms | 5.1 | 2.9 | 2.8 |

The first run reported lost messages for all the runtimes, because it waited only 10 s after the load. The second run waits 120 s and finds no loss. Do not use the `over_lost` and `after_*` values of S9 with MQTT in `vm-lot3/`.

### Restart of the broker (S16)

| Broker | Node-RED, lost | `t1`, lost |
|---|---|---|
| Kafka | - | 0 |
| JetStream | - | 23, not confirmed to the load generator |
| Mosquitto, QoS 1 | 10,020 | 10,000 |

## 4. Causes

- **JSON work.** A short `perf` profile of S17 on a laptop shows no single hot point. The allocator takes the largest part. The payload changes its form several times: JSON text, `serde_json::Value`, `Variant`, JavaScript object, then back. This is a probable cause. No correction has confirmed it.
- **Memory in an MQTT overload.** `mqtt in` has a channel without a limit between the connection and the Node (`mqtt_in.rs`). This comes from the code, not from a memory profile.

## 5. Limits

- The normal load of S17 is an assumption, not field data.
- Each runtime is one process. The same load on several processes is not measured.
- With 10 KB and MQTT, the three runtimes have the same rate, but not the same CPU cost. The limit is thus probably out of the runtimes.
- Nisshi answers in steps of 250 ms. Its rows show only that the Nodes are compatible.
- There is no test with TLS or a login, no long run (S13), and no measurement on an edge device.
