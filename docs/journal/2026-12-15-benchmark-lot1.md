# Benchmark against Node-RED, lot 1, 2026-12-15

## 1. Summary

This record gives the first results of the Scenarios S1 to S5 of `docs/architecture/performance.md`. All the numbers come from `bench/results/2026-12-15-lot1.jsonl`: 492 measurements, no failure.

- **Memory**: PNeX Flow uses 14 MiB at rest, Node-RED 141 MiB.
- **One core**: PNeX Flow uses less CPU, with two exceptions. A CPU loop in JavaScript costs more. The S2 base with 5000 elements costs the same with the shipped profile.
- **Four cores**: PNeX Flow is faster, but it uses more CPU than Node-RED in two cases. They are HTTP with 10 connections or more, and the `function` Node.
- **CPU loop in a `function` Node**: the shipped profile is 4.9 times slower than Node-RED on one core, and 8.4 times on four cores.

## 2. Conditions

| Item | Value |
|---|---|
| Machine | laptop, Intel Core Ultra 7 255H, 64 GB |
| Kernel | Linux 7.0.0-44-generic |
| Node-RED | 5.0.10, Node.js v26.14.0 |
| Load | ApacheBench 2.3, k6 v2.4.0 |
| Runtime under test | CPU 2 (one core), or CPUs 0 to 3 (four cores) |
| Load generator | CPUs 4 and 5 |

| Name in the file | Build |
|---|---|
| `node-red` | Upstream |
| `size` | code of `3ae6217`, shipped profile (`opt-level = "z"`), 17 MB without the symbols |
| `speed` | code of `3ae6217`, `opt-level = 3`, 26 MB |
| `before` | code of `105774f`, shipped profile. S1 and S4 only |

The binary `size` of the Run kept its symbols for `perf`. The code is the same.

Two series write to the same file. `size`, `speed` and `before` are the paths of the binaries:

```bash
python3 bench/bench.py --pnex before=... --pnex size=... --pnex speed=... \
  --only S1,S4 --idle-repeat 3 --repeat 3 --rest 10 --out bench/results/2026-12-15-lot1.jsonl
python3 bench/bench.py --pnex size=... --pnex speed=... \
  --only S2,S3,S5 --repeat 5 --warmup 2 --duration 4 --out bench/results/2026-12-15-lot1.jsonl
python3 bench/bench.py --report bench/results/2026-12-15-lot1.jsonl
```

The last command prints the median, the minimum and the maximum of each metric. The tables below give the medians.

### Limits of this Run

- An antivirus scan used almost one core from 00:00 to the end. The scheduler could put it on the cores of the Run. The script waits until the six cores are less than 15 % busy, but a scan on one of them can stay below this limit. The median of 5 repetitions reduces this effect. It does not remove it.
- The warm-up was 2 s, and each measurement 4 s.
- With four cores, `ab` has only one thread. It can limit the req/s of PNeX Flow.
- `ab` gives the latency in whole milliseconds. Use the Open load for the latency.
- A laptop does not represent an edge device.

## 3. Results

### S1 and S4: rest

Memory in MiB (PSS), after 20 s of rest.

| Flow | Node-RED | before | size | speed |
|---|---|---|---|---|
| empty | 141 | 13.2 | 13.6 | 15.2 |
| 100 `change` | 141 | 16.0 | 16.9 | 19.1 |
| 1000 `change` | 142 | 41.2 | 40.7 | 43.2 |
| 1 `function` | 141 | 14.1 | 14.8 | 17.7 |
| 10 `function` | 143 | 19.6 | 20.2 | 23.0 |
| 100 `function` | 159 | 68.3 | 69.3 | 72.0 |

With 100 `function` Nodes, PNeX Flow has 105 threads and Node-RED has 11.

The start of the empty Flow takes 50 ms (`size`) against 434 ms. Some starts took 1 to 2 s on the two runtimes. The cause is not known, thus the start times of the larger Flows are not reliable.

### S2 and S3: cost of one Hop

CPU µs, then elapsed µs.

| Node | Cores | Node-RED | size | speed |
|---|---|---|---|---|
| `junction` | 1 | 0.70, 0.70 | 0.29, 0.29 | 0.26, 0.26 |
| `junction` | 4 | 0.76, 0.70 | 0.44, 0.03 | 0.39, 0.04 |
| `change` | 1 | 0.88, 0.87 | 0.48, 0.48 | 0.35, 0.35 |
| `change` | 4 | 0.91, 0.81 | 0.73, 0.12 | 0.62, 0.11 |
| `function`, `return msg` | 1 | 7.06, 7.07 | 6.59, 6.59 | 4.90, 4.91 |
| `function`, `return msg` | 4 | **7.33**, 7.02 | **10.60**, 2.85 | **8.36**, 2.24 |
| `function`, one addition | 1 | 7.16, 7.16 | 6.52, 6.53 | 4.93, 4.94 |
| `function`, one addition | 4 | **7.61**, 7.27 | **10.58**, 2.82 | **8.54**, 2.28 |
| `function`, loop of 100,000 | 1 | **768**, 770 | **3756**, 3753 | **2198**, 2202 |
| `function`, loop of 100,000 | 4 | **1003**, 456 | **3930**, 3851 | **2281**, 2226 |

In bold: the rows where PNeX Flow uses more CPU than Node-RED.

The base (`http in`, `split`, `join`, `http response`) with 5000 elements has this CPU cost on one core: Node-RED 13.6 ms, `size` 13.9 ms, `speed` 10.4 ms. On four cores: 14.3, 15.0 and 11.8 ms. The difference between Node-RED and `size` is in the spread of the measurements.

With `msg.req` in each Msg and 2000 elements, the peak memory on one core is 312 MiB for Node-RED and 21 MiB for `size`.

### S5: HTTP

| Load | Cores | Metric | Node-RED | size | speed |
|---|---|---|---|---|---|
| 1 connection | 1 | req/s | 35,900 | 44,600 | 53,700 |
| | | CPU µs for each request | 24.0 | 17.4 | 13.8 |
| 10 connections | 1 | req/s | 49,200 | 62,300 | 79,800 |
| | | CPU µs for each request | 19.9 | 15.8 | 12.5 |
| 100 connections | 1 | req/s | 50,300 | 63,700 | 84,200 |
| | | CPU µs for each request | 19.9 | 15.7 | 11.9 |
| | | peak memory, MiB | 322 | 18.4 | 20.0 |
| 1 connection | 4 | req/s | 34,800 | 43,500 | 50,400 |
| | | CPU µs for each request | 25.3 | 17.7 | 14.5 |
| 10 connections | 4 | req/s | 49,200 | 99,100 | 110,500 |
| | | CPU µs for each request | **20.2** | **36.4** | **31.8** |
| 100 connections | 4 | req/s | 49,100 | 97,800 | 105,100 |
| | | CPU µs for each request | **20.6** | **37.1** | **33.2** |
| Open, 2000 req/s | 1 | p99, ms | 6.83 | 0.76 | 0.92 |
| Open, 2000 req/s | 4 | p99, ms | 1.62 | 0.78 | 0.72 |

There is no HTTP error and no wrong response.

## 4. Next work

1. The CPU cost on four cores: HTTP with 10 connections or more, and the `function` Node.
2. The speed of QuickJS in a CPU loop. The `speed` profile reduces the cost by 41 % on one core, but does not reach V8.
3. The memory and the thread of each `function` Node: about 0.55 MiB for each Node.
