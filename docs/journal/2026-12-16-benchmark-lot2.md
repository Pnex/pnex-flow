# Benchmark of lots 1 and 2, 2026-12-16

## 1. Summary

This record compares Node-RED and PNeX Flow with one thread (D30) on one core. It is the first Run with 5 repetitions on a quiet machine. The raw data is `bench/results/2026-12-16-lot2.jsonl`. It has 366 measurements and no failure.

- PNeX Flow uses less CPU and less memory than Node-RED in all the measured Scenarios, except one.
- **PNeX Flow loses the CPU loop in JavaScript.** A loop of 100,000 steps takes 1194 µs, against 762 µs for Node-RED. The previous value was about 2155 µs.
- The first measurements of lot 2 showed four more cases where PNeX Flow lost. §4 gives the corrections.

## 2. Conditions

| Item | Value |
|---|---|
| Machine | laptop, Intel Core Ultra 7 255H, 64 GB |
| Kernel | Linux 7.0.0-44-generic |
| Node-RED | 5.0.10, Node.js v26.14.0 |
| Compilers | rustc 1.99.0, GCC 13.3.0 |
| Load | ApacheBench 2.3, k6 v2.4.0 |
| Runtime under test | CPU 2 |
| Load generator | CPUs 4 and 5 |
| Code of `pnex` | commit "Update QuickJS and let GCC inline its functions" |

```bash
cargo build --release -p pnex-flow-app
python3 bench/bench.py --pnex pnex=target/release/pnex-flow --match '1 core|change$|function$' \
  --repeat 5 --idle-repeat 3 --rest 5 --warmup 3 --duration 3 --quiet-timeout 10 \
  --out bench/results/2026-12-16-lot2.jsonl
python3 bench/bench.py --report bench/results/2026-12-16-lot2.jsonl
```

The tables give the medians. The last command also prints the minimum and the maximum.

## 3. Results

### CPU µs for each Hop

| Scenario | Node | Node-RED | PNeX Flow |
|---|---|---|---|
| S2 | `junction` | 0.67 | 0.25 |
| S2 | `change` | 0.80 | 0.33 |
| S3 | `function`, `return msg` | 6.96 | 3.11 |
| S3 | `function`, small change | 6.96 | 3.05 |
| S3 | `function`, loop of 100,000 | 762 | **1194** |
| S6 | `switch` | 0.78 | 0.59 |
| S6 | `json` | 0.78 | 0.50 |
| S6 | `template` | 2.08 | 0.72 |
| S6 | `template`, Msg of 10 KB | 1.94 | 0.77 |
| S6 | `change` with JSONata | 4.29 | 0.94 |
| S6 | `change` with JSONata, Msg of 10 KB | 4.80 | 0.98 |
| S6 | `function`, Msg of 10 KB | 6.94 | 3.58 |
| S8 | Context, `memory` | 1.31 | 0.79 |
| S8 | Context, `localfilesystem` | 2.61 | 1.01 |
| S8 | Context in a `function` | 7.33 | 5.00 |

In bold, the case where PNeX Flow uses more CPU than Node-RED.

### Fan-out (S7), CPU µs for the whole Flow and one Msg

| Wires | Payload | Node-RED | PNeX Flow |
|---|---|---|---|
| 1 | 100 B | 4.90 | 2.96 |
| 4 | 100 B | 13.80 | 5.33 |
| 16 | 100 B | 45.00 | 14.95 |
| 1 | 10 KB | 12.06 | 9.00 |
| 4 | 10 KB | 59.39 | 29.20 |
| 16 | 10 KB | 214.08 | 110.82 |

### HTTP (S5)

| Load | Metric | Node-RED | PNeX Flow |
|---|---|---|---|
| 1 connection | req/s | 36,600 | 55,600 |
| 10 connections | req/s | 52,200 | 82,300 |
| 100 connections | req/s | 51,100 | 85,600 |
| 100 connections | CPU µs for each request | 19.6 | 11.7 |
| 100 connections | peak memory, MiB | 322 | 20 |
| Open load, 2000 req/s | p99, ms | 6.2 | 0.5 |

### Memory at rest (MiB of PSS) and start time (ms)

| Flow | Node-RED, memory | PNeX Flow, memory | Node-RED, start | PNeX Flow, start |
|---|---|---|---|---|
| Empty | 140 | 15 | 427 | 45 |
| 100 `change` | 140 | 19 | 459 | 84 |
| 1000 `change` | 141 | 43 | 446 | 193 |
| 1 `function` | 140 | 18 | 418 | 50 |
| 10 `function` | 143 | 20 | 424 | 82 |
| 100 `function` | 158 | 45 | 516 | 175 |

## 4. Corrections

The column "Before" is commit `91539f7`. It comes from one repetition on a busy machine, in `bench/results/2026-12-16-lot2-before.jsonl`. Use it for the order of size only.

| Scenario | Before, CPU µs | After, CPU µs | Correction |
|---|---|---|---|
| `template` | 29 | 0.72 | The template is parsed one time. The renderer follows mustache.js |
| `template`, 10 KB | 60 | 0.77 | As above, and the Msg is not converted to JSON |
| `change` with JSONata, 10 KB | 15.8 | 0.98 | JSONata converts only the properties that the expression reads |
| `function`, 10 KB | 53 | 3.58 | A script converts a large value only when it reads this value |
| Context in a `function` | 8.8 | 5.00 | A call of a script costs less |

### QuickJS

The CPU loop was measured alone, out of the runtime, in a small program that is not in this repository. Each value is in µs.

| Engine | Without the flag | With `-fno-semantic-interposition` |
|---|---|---|
| `rquickjs` 0.11 (previous) | 2115 | 1639 |
| `rquickjs` 0.12.2 (D32) | 1762 | 1203 |
| `rquickjs` 0.13 | not measured | 1202 |
| `rquickjs` 0.14 | not measured | 1189 |
| `rquickjs` 0.15 | 1740 | 1191 |

The `quickjs-jit` fork takes 1190 µs without its JIT, and 2577 µs with it. D32 gives the reasons for the selected version.

### Effect on the size and the memory

| Item | Before | After |
|---|---|---|
| Binary, bytes | 26,175,664 | 26,362,848 |
| Memory at rest, 100 `function` Nodes, MiB | 44 | 45 |

## 5. Limits

- The Run has one core only. There is no new measurement with four cores or with `--threads 4`.
- The warm-up was 3 s, and each measurement 3 s. A longer warm-up can help Node-RED.
- The memory at rest was read 10 s after the start, not 30 s.
- For `change` with JSONata, one of the 5 repetitions of Node-RED took half the time of the others. With this value, Node-RED uses about 2.2 µs. PNeX Flow stays in front.
- In "Context in a `function`", PNeX Flow has 16 to 20 threads and a peak of 93 MiB. The probable cause is `block_in_place` in `utils/async_util.rs`. This was not checked.
- S7 with a payload of 1 MB and S9 (back-pressure) are not measured.
- The laptop does not represent an edge device, and the Flows are synthetic.

## 6. Checks

The Spec tests give 3014 passed, 327 skipped and 0 failed. The Rust tests, `cargo fmt` and clippy pass.

## 7. Next work

1. Find why a `function` that reads the Context starts more threads.
2. Measure S9, then the reference device.
3. The CPU loop stays slower than in Node-RED. QuickJS is an interpreter, and V8 compiles the hot code. A runtime with V8 was not measured. Its size and its memory are a risk for D1.
