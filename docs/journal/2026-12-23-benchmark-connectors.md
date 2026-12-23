# Benchmark of the engine with the Connectors lots, 2026-12-23

## 1. Summary

This record checks that the lots C1 to C6 of `connectors.md` do not slow the engine. It compares Node-RED and three builds of PNeX Flow. The raw data is `bench/results/2026-12-23-connectors.jsonl`. It has 196 measurements and no failure.

- The CPU cost of a Hop is the same in the three builds, within the noise of the measurement.
- The build with all the features uses 2 to 5 MiB more memory at rest than `main`.
- PNeX Flow uses about half of the CPU time of Node-RED for a Hop and for an HTTP request.

This record does not measure a Flow that calls a Connector, a database or an AI model.

## 2. Conditions

| Item | Value |
|---|---|
| Machine | laptop, with builds and a video export of other work during the Run |
| `main` | commit `5fbd12e`, default features, binary of 26.93 MB |
| `default` | commit `c0a6c32`, default features, binary of 26.96 MB |
| `full` | commit `c0a6c32`, feature `full`, binary of 41.3 MB |
| Node-RED | 5.0.12 |
| Runtime under test | one core |
| Repetitions | 5, or 3 for the memory at rest |

```bash
python3 bench/bench.py --pnex main=<binary> --pnex default=<binary> --pnex full=<binary> --only S1,S2,S5 \
  --match 'change$|(base|junction|change) .*(1 core|one)|conn, .*(1 core|one)|open.*(1 core|one)' \
  --repeat 5 --idle-repeat 3 --rest 6 --warmup 3 --duration 5 --quiet-timeout 60 --out out/bench.jsonl
```

## 3. Results

The tables give the medians.

| Metric | Node-RED | `main` | `default` | `full` |
|---|---|---|---|---|
| Hop, `change`, CPU µs | 0.87 | 0.44 | 0.45 | 0.45 |
| Hop, `junction`, CPU µs | 0.69 | 0.31 | 0.32 | 0.33 |
| HTTP, 10 connections, req/s | 43,400 | 83,800 | 83,000 | 84,600 |
| HTTP, 100 connections, req/s | 46,300 | 89,200 | 86,000 | 89,400 |
| HTTP, 100 connections, CPU µs for each request | 21.6 | 11.2 | 11.6 | 11.2 |
| HTTP, 100 connections, peak memory, MiB | 327 | 18 | 17 | 21 |
| HTTP, open load of 2000 req/s, p99, ms | 9.8 | 3.2 | 1.0 | 1.0 |
| Memory at rest, empty Flow, MiB | 120 | 15.5 | 12.7 | 20.6 |
| Memory at rest, 100 `change`, MiB | 146 | 19.0 | 16.9 | 21.3 |
| Memory at rest, 1000 `change`, MiB | 122 | 39.1 | 37.3 | 43.0 |

## 4. Limits

- The machine was busy: up to 99 % of CPU use before a measurement. This Run finds a large difference only. It cannot find a difference of some percent.
- The p99 of `main` goes from 1.0 to 3.8 ms between the repetitions. Do not read an improvement in the 1.0 ms of `default`.
- The start times go from 26 to 1302 ms for PNeX Flow. They have no value here, and the table does not give them.

## 5. Next work

1. Measure a Flow that calls a Connector and a database, with a mock server.
2. Repeat the Run on a machine with no other work.
