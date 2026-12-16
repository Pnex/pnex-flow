# Benchmark with one thread, 2026-12-16

## 1. Summary

This record compares Node-RED, PNeX Flow with one thread (the new default, D30) and PNeX Flow with four threads. The two PNeX Flow runtimes use `opt-level = 3` (D31). The raw data is `bench/results/2026-12-16-one-thread.jsonl`: 93 measurements, no failure.

**Caution:** This is a preliminary Run. Each measurement was done one time only. Read §4 before you use a number.

- With one thread, PNeX Flow uses less CPU and less memory than Node-RED in all the measured Scenarios, except the CPU loop in JavaScript.
- In the CPU loop, Node-RED is 2.8 times faster on one core and 4.4 times faster on four cores.
- With four threads and four cores, PNeX Flow gives the most requests per second. It then uses more CPU for each request than Node-RED.

## 2. Conditions

The machine, the kernel, the tools and the cores are those of `2026-12-15-benchmark-lot1.md` §2.

| Name in the file | Build |
|---|---|
| `node-red` | Upstream 5.0.10, Node.js v26.14.0 |
| `t1` | PNeX Flow, `--threads 1` (default) |
| `t4` | PNeX Flow, `--threads 4` |

The code of `t1` and `t4` is commit `12e75bf` plus the changes of D30 and D31, before their commit.

Scenarios S2 to S5, with `--repeat 1 --idle-repeat 1 --rest 2 --warmup 1 --duration 3 --quiet-timeout 20`.

## 3. Results

"Cores" is the number of cores that the runtime can use.

### HTTP, 100 connections

| Cores | Metric | Node-RED | 1 thread | 4 threads |
|---|---|---|---|---|
| 1 | req/s | 47,000 | 81,000 | 60,000 |
| 1 | CPU µs for each request | 21.4 | 12.3 | 16.7 |
| 4 | req/s | 46,900 | 79,100 | 114,400 |
| 4 | CPU µs for each request | 21.6 | 12.6 | **30.6** |
| 4 | peak memory, MiB | 334 | 19 | 25 |

The Open load of 2000 req/s on four cores gives this p99: 1.3 ms for Node-RED, 0.9 ms for PNeX Flow.

### CPU µs for each Hop

| Node | Cores | Node-RED | 1 thread | 4 threads |
|---|---|---|---|---|
| `junction` | 1 | 0.69 | 0.27 | 0.43 |
| `junction` | 4 | 0.75 | 0.26 | 0.33 |
| `change` | 1 | 0.84 | 0.37 | 0.68 |
| `change` | 4 | 0.97 | 0.36 | 0.59 |
| `function`, `return msg` | 1 | 7.10 | 4.33 | 4.91 |
| `function`, `return msg` | 4 | 7.46 | 4.46 | **7.68** |
| `function`, loop of 100,000 | 1 | 767 | **2155** | **2197** |
| `function`, loop of 100,000 | 4 | 1035 | **2184** | **2269** |

In bold: the cases where PNeX Flow uses more CPU than Node-RED.

With one thread, the elapsed time of a Hop is equal to its CPU time. With four threads and four cores, it is lower: 2.07 µs for `return msg`, against 4.48 µs with one thread and 7.18 µs for Node-RED.

### Memory at rest, MiB of PSS

| Flow | Node-RED | 1 thread | 4 threads |
|---|---|---|---|
| 1 `function` | 139 | 17 | 18 |
| 10 `function` | 143 | 19 | 23 |
| 100 `function` | 159 | 44 | 72 |

With 100 `function` Nodes, PNeX Flow has 3 threads with `--threads 1`, and 106 with `--threads 4`.

## 4. Limits

- Each measurement was done one time. There is no median and no spread. Do not draw a conclusion from a small difference.
- An antivirus scan ran during the Run. For 49 of the 93 measurements, the cores were more than 15 % busy at the start. The highest value was 32 %.
- The warm-up was 1 s, and each measurement 3 s. A longer warm-up can help Node-RED, because V8 compiles the hot code.
- `ab` has only one thread. It can limit the req/s of PNeX Flow with four threads.
- The memory at rest was read 4 s after the start, not 30 s.
- The laptop does not represent an edge device.
- The Flows are synthetic. S1, the common Nodes of lot 2 and the long Run of lot 3 are not measured here.

## 5. Next work

Do this Run again with 5 repetitions and no other load, then on the reference device.
