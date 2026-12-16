#!/usr/bin/env python3
"""Benchmark PNeX Flow against Node-RED (docs/architecture/performance.md), Linux only.

    python3 bench/bench.py --pnex z=target/release/pnex-flow --out raw.jsonl
    python3 bench/bench.py --report raw.jsonl

Each runtime gets the same flows.json, runs alone, and is pinned to its own cores. One JSON line
for each measurement goes to --out. Needs `ab` (Closed load), `k6` (Open load) and `node`.
"""

import argparse
import http.client
import json
import os
import re
import shlex
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NODE_RED = ROOT / "3rd-party/node-red/packages/node_modules/node-red/red.js"
K6_SCRIPT = Path(__file__).with_name("open-load.k6.js")
TICK = os.sysconf("SC_CLK_TCK")
PORT = 18990
URL = f"http://127.0.0.1:{PORT}"

SETTINGS_JS = """module.exports = {
  uiHost: "127.0.0.1", uiPort: %d, httpAdminRoot: false, flowFile: "flows.json",
  credentialSecret: false,
  contextStorage: { default: "memory", memory: { module: "memory" }, file: { module: "localfilesystem" } }, telemetry: { enabled: false },
  logging: { console: { level: "warn", metrics: false, audit: false } }
};
"""

PNEX_TOML = """[runtime.context]
default = "memory"
[runtime.context.stores]
memory = { provider = "memory" }
file = { provider = "localfilesystem" }
"""

# ---------------------------------------------------------------- flows


def node(id, type, wires=(), **props):
    return {"id": id, "type": type, "z": "tab", "x": 0, "y": 0, "wires": [list(wires)], **props}


def function(id, wires, body):
    return node(id, "function", wires, func=body, outputs=1, timeout=0, initialize="", finalize="", libs=[])


def change(id, wires):
    return node(id, "change", wires, rules=[{"t": "set", "p": "topic", "pt": "msg", "to": "x", "tot": "str"}])


def junction(id, wires):
    return node(id, "junction", wires)


def as_list(value):
    return value if isinstance(value, list) else [value]


def base_flow():
    return [
        {"id": "tab", "type": "tab", "label": "bench", "disabled": False},
        node("ping", "http in", ["pong"], url="/ping", method="get", upload=False),
        {**node("pong", "http response", statusCode="", headers={}), "wires": []},
    ]


def idle_flow(count, make):
    """`count` nodes at rest: nothing is sent to them."""
    return base_flow() + [make(f"n{i}", []) for i in range(count)]


def set_rule(prop, to, tot, pt="msg"):
    return {"t": "set", "p": prop, "pt": pt, "to": to, "tot": tot}


def set_node(*rules):
    return lambda id, wires: node(id, "change", wires, rules=[set_rule(*rule) for rule in rules])


def switch(id, wires):
    return node(id, "switch", wires, property="payload", propertyType="msg", rules=[{"t": "gte", "v": "0", "vt": "num"}],
                checkall="true", repair=False, outputs=1)


def template(id, wires):
    return node(id, "template", wires, field="topic", fieldType="msg", format="handlebars", syntax="mustache",
                template="value={{payload}} of {{topic}}", output="str")


def json_node(id, wires):
    """n0 writes the text, n1 parses it, and so on: an even number of nodes gives the input back."""
    return node(id, "json", wires, property="payload", action="str" if int(id[1:]) % 2 == 0 else "obj", pretty=False)


def fan(width):
    """One output to `width` `change` nodes that each write in msg.data. Only the first goes on."""
    write = set_node(("data.k0", "x", "str"))

    def make(id, wires):
        return [junction(id, [f"{id}c{i}" for i in range(width)])] + [
            write(f"{id}c{i}", wires if i == 0 else []) for i in range(width)]

    return make


def hop_flow(count, make, keep_req=False, data_bytes=0):
    """http in -> drop msg.req -> split -> `count` nodes -> join -> http response.

    `msg.req` holds the request body: with `keep_req`, each Msg of the split carries it.
    `data_bytes`: each Msg also carries an object of about this size in `msg.data`.
    """
    drop = [{"t": "delete", "p": "req", "pt": "msg"}]
    if data_bytes:
        data = {f"k{i}": "v" * 90 for i in range(data_bytes // 100)}
        drop.append(set_rule("data", json.dumps(data), "json"))
    chain = [f"n{i}" for i in range(count)] + ["join"]
    return base_flow() + [
        node("in", "http in", ["split" if keep_req else "drop"], url="/hops", method="post", upload=False),
        node("drop", "change", ["split"], rules=drop),
        node("split", "split", [chain[0]], splt="\\n", spltType="str", arraySplt=1, arraySpltType="len",
             stream=False, addname="", property="payload"),
        *(item for i in range(count) for item in as_list(make(chain[i], [chain[i + 1]]))),
        node("join", "join", ["out"], mode="auto", build="string", property="payload", propertyType="msg",
             key="topic", joiner="\\n", joinerType="str", accumulate=False, timeout="", count="",
             reduceRight=False),
        {**node("out", "http response", statusCode="", headers={}), "wires": []},
    ]


LOOP = "let s = 0; for (let i = 0; i < 100000; i++) { s = (s + i * 7) % 1000003; } msg.payload += s - s; return msg;"

# scenario, name, node maker, K nodes, N messages, value added to each element by one node.
# K = 0 is the base: its cost is removed from the other rows with the same N.
HOPS = [
    ("S2", "base", junction, 0, 5000, 0),
    ("S2", "junction", junction, 10, 5000, 0),
    ("S2", "change", change, 10, 5000, 0),
    ("S3", "function-return", lambda i, w: function(i, w, "return msg;"), 10, 5000, 0),
    ("S3", "function-add", lambda i, w: function(i, w, "msg.payload = msg.payload + 1; return msg;"), 10, 5000, 1),
    ("S2", "base", junction, 0, 200, 0),
    ("S3", "function-loop", lambda i, w: function(i, w, LOOP), 1, 200, 0),
]
# Lot 2: name, node maker, K, N, value added by one node, bytes of msg.data.
NEXT_HOPS = [
    ("S6", "switch", switch, 10, 2000, 0, 0),
    ("S6", "change-jsonata", set_node(("payload", "payload + 1", "jsonata")), 10, 2000, 1, 0),
    ("S6", "template", template, 10, 2000, 0, 0),
    ("S6", "json", json_node, 10, 2000, 0, 0),
    ("S6", "change-jsonata-10k", set_node(("payload", "payload + 1", "jsonata")), 10, 200, 1, 10_000),
    ("S6", "template-10k", template, 10, 200, 0, 10_000),
    ("S6", "function-10k", lambda i, w: function(i, w, "return msg;"), 10, 200, 0, 10_000),
    *(("S7", f"fan-{width}-{label}", fan(width), 1, n, 0, size)
      for width in (1, 4, 16) for label, size, n in (("100", 100, 2000), ("10k", 10_000, 200))),
    *(("S8", f"context-{store}", set_node((f"#:({store})::v", "payload", "msg", "flow"),
                                          ("topic", f"#:({store})::v", "flow")), 10, 2000, 0, 0)
      for store in ("memory", "file")),
    ("S8", "function-context", lambda i, w: function(i, w, "flow.set('v', msg.payload); msg.topic = flow.get('v'); return msg;"),
     10, 2000, 0, 0),
]
# The request body stays in msg.req: N messages that each carry N elements.
KEEP_REQ = (500, 1000, 2000)

# ---------------------------------------------------------------- probes


def proc_cpu_us(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) * 1_000_000 / TICK


def proc_field(path, key):
    return int(re.search(rf"^{key}:\s+(\d+)", Path(path).read_text(), re.M).group(1))


def cpu_set(text):
    out = set()
    for part in text.split(","):
        first, _, last = part.partition("-")
        out |= set(range(int(first), int(last or first) + 1))
    return out


def busy_percent(cpus, seconds=1.0):
    def read():
        total = idle = 0
        for line in Path("/proc/stat").read_text().splitlines():
            m = re.match(r"cpu(\d+) (.*)", line)
            if m and int(m[1]) in cpus:
                values = [int(v) for v in m[2].split()[:8]]
                total, idle = total + sum(values), idle + values[3] + values[4]
        return total, idle

    t0, i0 = read()
    time.sleep(seconds)
    t1, i1 = read()
    return 100 * (1 - (i1 - i0) / max(1, t1 - t0))


def wait_quiet(cpus, timeout, limit=15.0):
    """Other programs share the machine: start only when the cores of the measurement are free."""
    end = time.monotonic() + timeout
    while (busy := busy_percent(cpus)) > limit:
        if time.monotonic() > end:
            print(f"warning: cores still {busy:.0f} % busy, measuring anyway", file=sys.stderr)
            break
        time.sleep(2)
    return round(busy, 1)


# ---------------------------------------------------------------- runtimes


class Server:
    def __init__(self, runtime, binary, flow, cpus):
        self.dir = tempfile.TemporaryDirectory(prefix="pnex-bench-")
        home = Path(self.dir.name)
        flows = home / "flows.json"
        flows.write_text(json.dumps(flow))
        if runtime == "node-red":
            settings = home / "settings.js"
            settings.write_text(SETTINGS_JS % PORT)
            cmd = ["node", str(NODE_RED), "-s", str(settings), "-u", str(home), str(flows)]
        else:
            (home / "pnex-flow.toml").write_text(PNEX_TOML)
            binary, *options = shlex.split(binary)
            cmd = [str(Path(binary).resolve()), "--home", str(home), "-v", "0", "run", str(flows),
                   "--headless", "--bind", f"127.0.0.1:{PORT}", *options]
        self.log = open(home / "log.txt", "w+")
        started = time.monotonic()
        self.process = subprocess.Popen(["taskset", "-c", cpus, *cmd], cwd=home, stdout=self.log, stderr=self.log,
                                        env={**os.environ, "NODE_ENV": "production"})
        self.pid = self.process.pid  # taskset replaces itself with the command
        while True:
            try:
                with urllib.request.urlopen(f"{URL}/ping?a=1", timeout=5) as response:
                    self.ping = json.loads(response.read())
                    break
            except (urllib.error.URLError, ConnectionError):
                if self.process.poll() is not None or time.monotonic() - started > 60:
                    self.log.seek(0)
                    text = self.log.read()[-2000:]
                    self.__exit__()
                    raise RuntimeError(f"{runtime} did not start:\n{text}")
                time.sleep(0.002)
        self.start_ms = (time.monotonic() - started) * 1000
        assert self.ping == {"a": "1"}, self.ping

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.process.poll() is None:
            self.process.send_signal(signal.SIGTERM)
            try:
                self.process.wait(20)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        self.log.close()
        self.dir.cleanup()

    def memory(self):
        return {
            "pss_mib": proc_field(f"/proc/{self.pid}/smaps_rollup", "Pss") / 1024,
            "peak_mib": proc_field(f"/proc/{self.pid}/status", "VmHWM") / 1024,
            "threads": proc_field(f"/proc/{self.pid}/status", "Threads"),
        }


# ---------------------------------------------------------------- scenarios


def run_idle(server, args):
    time.sleep(args.rest)
    cpu, start = proc_cpu_us(server.pid), time.monotonic()
    time.sleep(args.rest)
    idle = (proc_cpu_us(server.pid) - cpu) / (time.monotonic() - start) / 10_000
    return {"start_ms": server.start_ms, "idle_cpu_pct": idle, **server.memory()}


def run_hops(server, args, count, added):
    data = list(range(count))
    body = json.dumps(data).encode()
    expected = [v + added for v in data]
    request = urllib.request.Request(f"{URL}/hops", body, {"Content-Type": "application/json"})

    def once():
        with urllib.request.urlopen(request, timeout=120) as response:
            result = json.loads(response.read())
        assert result == expected, "the response is not the expected array"

    end = time.monotonic() + args.warmup
    once()
    while time.monotonic() < end:
        once()
    cpu, start, requests = proc_cpu_us(server.pid), time.monotonic(), 0
    while time.monotonic() - start < args.duration:
        once()
        requests += 1
    wall = (time.monotonic() - start) * 1_000_000
    return {"wall_us": wall / requests, "cpu_us": (proc_cpu_us(server.pid) - cpu) / requests,
            "requests": requests, **server.memory()}


def run_closed(server, args, connections):
    def ab(seconds):
        cmd = ["taskset", "-c", args.load_cpus, "ab", "-k", "-q", "-c", str(connections), "-t", str(seconds),
               "-n", "3000000", f"{URL}/ping?a=1"]
        return subprocess.run(cmd, capture_output=True, text=True, check=True).stdout

    def value(pattern, text):
        return float(re.search(pattern, text, re.M).group(1))

    ab(args.warmup)
    cpu, start = proc_cpu_us(server.pid), time.monotonic()
    text = ab(args.duration)
    wall = time.monotonic() - start
    used = proc_cpu_us(server.pid) - cpu
    done = value(r"^Complete requests:\s+(\d+)", text)
    non_2xx = re.search(r"^Non-2xx responses:\s+(\d+)", text, re.M)
    errors = value(r"^Failed requests:\s+(\d+)", text) + (int(non_2xx[1]) if non_2xx else 0)
    return {"rps": value(r"^Requests per second:\s+([\d.]+)", text), "cpu_us": used / done, "errors": errors,
            "server_cores": used / wall / 1_000_000, "p50_ms": value(r"^\s+50%\s+(\d+)", text),
            "p99_ms": value(r"^\s+99%\s+(\d+)", text), **server.memory()}


def run_open(server, args, rate):
    with tempfile.TemporaryDirectory() as tmp:
        summary = Path(tmp, "summary.json")
        variables = {"URL": f"{URL}/ping?a=1", "RATE": rate, "DURATION": f"{args.warmup + args.duration}s",
                     "SUMMARY": summary}
        subprocess.run(["taskset", "-c", args.load_cpus, "k6", "run", "-q", "--no-usage-report",
                        *(f"-e{key}={value}" for key, value in variables.items()), str(K6_SCRIPT)],
                       check=True, capture_output=True, env={**os.environ, "GOMAXPROCS": "2"})
        metrics = json.loads(summary.read_text())["metrics"]
    values = metrics["http_req_duration"]["values"]
    return {"p50_ms": values["med"], "p95_ms": values["p(95)"], "p99_ms": values["p(99)"], "max_ms": values["max"],
            "rps": metrics["http_reqs"]["values"]["rate"],
            "errors": metrics["http_req_failed"]["values"]["rate"],
            "dropped": metrics.get("dropped_iterations", {"values": {"count": 0}})["values"]["count"]}


def scenarios(args):
    """(scenario id, variant, flow, cores, probe)"""
    one, many = args.one_cpu, args.many_cpus
    for count in (0, 100, 1000):
        yield "S1", f"{count} change", idle_flow(count, change), many, lambda s: run_idle(s, args)
    for count in (1, 10, 100):
        flow = idle_flow(count, lambda i, w: function(i, w, "return msg;"))
        yield "S4", f"{count} function", flow, many, lambda s: run_idle(s, args)
    for label, cpus in (("1 core", one), ("4 cores", many)):
        for sid, name, make, k, n, added in HOPS:
            yield (sid, f"{name} K={k} N={n}, {label}", hop_flow(k, make), cpus,
                   lambda s, n=n, a=added * k: run_hops(s, args, n, a))
        for n, size in sorted({(hop[4], hop[6]) for hop in NEXT_HOPS}):
            yield ("S6", f"base-{size} K=0 N={n}, {label}", hop_flow(0, junction, data_bytes=size), cpus,
                   lambda s, n=n: run_hops(s, args, n, 0))
        for sid, name, make, k, n, added, size in NEXT_HOPS:
            yield (sid, f"{name} K={k} N={n}, {label}", hop_flow(k, make, data_bytes=size), cpus,
                   lambda s, n=n, a=added * k: run_hops(s, args, n, a))
        for n in KEEP_REQ:
            yield ("S2", f"keep-req K=0 N={n}, {label}", hop_flow(0, junction, keep_req=True), cpus,
                   lambda s, n=n: run_hops(s, args, n, 0))
        for connections in (1, 10, 100):
            yield ("S5", f"closed, {connections} conn, {label}", base_flow(), cpus,
                   lambda s, c=connections: run_closed(s, args, c))
        yield "S5", f"open, {args.rate} req/s, {label}", base_flow(), cpus, lambda s: run_open(s, args, args.rate)


def run(args):
    runtimes = [("node-red", None)] + [tuple(item.split("=", 1)) for item in args.pnex]
    cpus = cpu_set(args.many_cpus) | cpu_set(args.load_cpus)
    # The probe itself stays with the load generator, away from the runtime under test.
    os.sched_setaffinity(0, cpu_set(args.load_cpus))
    with open(args.out, "a") as out:
        for repeat in range(args.repeat):
            for sid, variant, flow, server_cpus, probe in scenarios(args):
                if args.only and sid not in args.only.split(","):
                    continue
                if args.match and not re.search(args.match, variant):
                    continue
                if sid in ("S1", "S4") and repeat >= args.idle_repeat:
                    continue
                # Alternate the order: a slow drift of the machine must not favour one runtime.
                for name, binary in runtimes if repeat % 2 == 0 else reversed(runtimes):
                    row = {"scenario": sid, "variant": variant, "runtime": name, "repeat": repeat,
                           "busy_before": wait_quiet(cpus, timeout=args.quiet_timeout)}
                    try:
                        with Server(name, binary, flow, server_cpus) as server:
                            row |= probe(server)
                    except (RuntimeError, AssertionError, OSError, http.client.HTTPException,
                            subprocess.CalledProcessError) as e:
                        row["failed"] = f"{type(e).__name__}: {e}"
                    out.write(json.dumps(row) + "\n")
                    out.flush()
                    print(repeat, sid, variant, name, row.get("failed", "ok"), flush=True)


def report(path):
    """Median [min - max] of each metric, then the cost of one Hop."""
    groups, failed = defaultdict(lambda: defaultdict(list)), []
    for line in Path(path).read_text().splitlines():
        row = json.loads(line)
        if "failed" in row:
            failed.append(row)
            continue
        key = row["scenario"], row["variant"], row["runtime"]
        for metric, value in row.items():
            if isinstance(value, (int, float)) and metric != "repeat":
                groups[key][metric].append(value)
    for key, metrics in sorted(groups.items()):
        cells = (f"{m}={statistics.median(v):.4g} [{min(v):.4g} - {max(v):.4g}]" for m, v in metrics.items())
        print(" | ".join(key), "|", ", ".join(cells))
    print("\nCost of one Hop, from the medians (µs)")
    for (sid, variant, runtime), metrics in sorted(groups.items()):
        m = re.match(r"(\S+) K=(\d+) N=(\d+), (.*)", variant)
        if not m or m[2] == "0":
            continue
        size = {"10k": 10_000, "100": 100}.get(m[1].rsplit("-", 1)[-1], 0)
        base = (groups.get(("S6", f"base-{size} K=0 N={m[3]}, {m[4]}", runtime)) if sid in ("S6", "S7", "S8")
                else groups.get(("S2", f"base K=0 N={m[3]}, {m[4]}", runtime)))
        if sid == "S7":
            # Node-RED copies msg.data in `split`, PNeX Flow at the first write: only the whole Flow compares them.
            cost = {k: statistics.median(metrics[k]) / int(m[3]) for k in ("wall_us", "cpu_us")}
            print(f"{sid} | {m[1]}, {m[4]} | {runtime} | whole Flow, one Msg: wall={cost['wall_us']:.2f} cpu={cost['cpu_us']:.2f}")
        elif base:
            cost = {k: (statistics.median(metrics[k]) - statistics.median(base[k])) / (int(m[2]) * int(m[3]))
                    for k in ("wall_us", "cpu_us")}
            print(f"{sid} | {m[1]}, {m[4]} | {runtime} | wall={cost['wall_us']:.2f} cpu={cost['cpu_us']:.2f}")
    for row in failed:
        print("FAILED", row)


def limit_memory(limit):
    """Run again in a systemd scope: a runtime that leaks is killed, not the rest of the machine."""
    if "PNEX_BENCH_SCOPE" not in os.environ:
        os.environ["PNEX_BENCH_SCOPE"] = limit
        os.execvp("systemd-run", ["systemd-run", "--user", "--scope", "-q", "-p", f"MemoryMax={limit}",
                                  "-p", "MemorySwapMax=0", "-p", "OOMPolicy=continue", sys.executable, *sys.argv])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--pnex", action="append", default=[], metavar="NAME=BINARY",
                        help="repeatable; options of `run` can follow the binary: t4='pnex-flow --threads 4'")
    parser.add_argument("--out", default="bench.jsonl")
    parser.add_argument("--report", metavar="JSONL", help="print the summary of a raw file and exit")
    parser.add_argument("--only", help="scenario ids, for example S1,S5")
    parser.add_argument("--match", help="keep only the variants that match this regular expression")
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--idle-repeat", type=int, default=3, help="repetitions of S1 and S4")
    parser.add_argument("--rest", type=int, default=15, help="S1 and S4: seconds of rest, then of CPU measurement")
    parser.add_argument("--warmup", type=int, default=5)
    parser.add_argument("--duration", type=int, default=8)
    parser.add_argument("--rate", type=int, default=2000, help="S5 Open load, req/s")
    parser.add_argument("--memory-max", default="4G", help="limit for the bench and the runtime under test")
    parser.add_argument("--quiet-timeout", type=int, default=600, help="seconds to wait for free cores")
    parser.add_argument("--one-cpu", default="2")
    parser.add_argument("--many-cpus", default="0-3")
    parser.add_argument("--load-cpus", default="4,5")
    args = parser.parse_args()
    if args.report:
        report(args.report)
        return
    limit_memory(args.memory_max)
    # SIGTERM must stop the runtime under test too: `with Server` does it on SystemExit.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    run(args)


if __name__ == "__main__":
    main()
