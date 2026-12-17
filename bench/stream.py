#!/usr/bin/env python3
"""Hard benchmarks: HTTP at scale, MQTT, Kafka, NATS, overload, broker cut, long run (lot 3). Linux only.

    cargo build --release --features full && cargo build --release --manifest-path bench/load/Cargo.toml
    python3 bench/stream.py --pnex t1=target/release/pnex-flow --out raw.jsonl
    python3 bench/stream.py --report raw.jsonl

It uses the runtimes and the rules of `bench.py`. The brokers run in Docker, on their own cores, and
start again for each measurement. `broker` rows have no flow: they give the limit of the broker and
of the load generator. Node-RED has no core node for Kafka and NATS: those rows have PNeX Flow only.
"""

import argparse
import json
import os
import resource
import signal
import socket
import statistics
import subprocess
import sys
import threading
import time
from collections import defaultdict
from pathlib import Path

import bench
from bench import base_flow, change, node, proc_cpu_us, proc_field, wait_quiet

LOAD = Path(__file__).resolve().parent / "load/target/release/pnex-flow-load"
CONTAINER = "pnex-flow-bench-broker"
# name: image, port, options of `docker run`, command
BROKERS = {
    "mosquitto": ("eclipse-mosquitto:2.0.22", 21883, [], ["mosquitto", "-c", "/bench/mosquitto.conf"]),
    "nisshi": ("ghcr.io/nisshi-io/nisshi:0.9.0", 29092, [],
               ["broker", "--listener-url", "tcp://127.0.0.1:29092", "--advertised-listener-url",
                "tcp://127.0.0.1:29092", "--storage-engine", "memory://nisshi/"]),
    "kafka": ("apache/kafka-native:4.1.0", 29092, [f"-e{key}={value}" for key, value in {
        "KAFKA_NODE_ID": 1, "KAFKA_PROCESS_ROLES": "broker,controller",
        "KAFKA_LISTENERS": "PLAINTEXT://127.0.0.1:29092,CONTROLLER://127.0.0.1:29093",
        "KAFKA_ADVERTISED_LISTENERS": "PLAINTEXT://127.0.0.1:29092",
        "KAFKA_CONTROLLER_LISTENER_NAMES": "CONTROLLER",
        "KAFKA_LISTENER_SECURITY_PROTOCOL_MAP": "CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT",
        "KAFKA_CONTROLLER_QUORUM_VOTERS": "1@127.0.0.1:29093", "KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR": 1,
        "KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR": 1, "KAFKA_TRANSACTION_STATE_LOG_MIN_ISR": 1,
        "KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS": 0}.items()], []),
    "nats": ("nats:2.12-alpine", 24222, [],
             ["nats-server", "-js", "-a", "127.0.0.1", "-p", "24222", "-sd", "/tmp/js"]),
}
MOSQUITTO = """listener 21883 127.0.0.1
allow_anonymous true
persistence false
# The flow must be the limit, not the queue of the broker.
max_queued_messages 0
max_inflight_messages 1000
"""
PROTOCOL_OF = {"mosquitto": "mqtt", "nisshi": "kafka", "kafka": "kafka"}


class Broker:
    def __init__(self, name, args):
        image, self.port, options, command = BROKERS[name]
        self.address = f"127.0.0.1:{self.port}"
        self.config = Path(args.out).resolve().with_suffix(".conf.d")
        self.config.mkdir(exist_ok=True)
        (self.config / "mosquitto.conf").write_text(MOSQUITTO)
        subprocess.run(["docker", "rm", "-f", CONTAINER], capture_output=True)
        subprocess.run(["docker", "run", "-d", "--name", CONTAINER, "--network", "host", "--cpuset-cpus",
                        args.broker_cpus, "--ulimit", "nofile=65536:65536", "-v", f"{self.config}:/bench:ro",
                        *options, image, *command], check=True, capture_output=True)
        self.wait()

    def wait(self):
        end = time.monotonic() + 60
        while time.monotonic() < end:
            try:
                socket.create_connection(("127.0.0.1", self.port), timeout=1).close()
                time.sleep(1)  # Kafka opens its port before its group coordinator is ready.
                return
            except OSError:
                time.sleep(0.1)
        logs = subprocess.run(["docker", "logs", "--tail", "20", CONTAINER], capture_output=True, text=True)
        raise RuntimeError(f"the broker did not start: {logs.stdout}{logs.stderr}")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        subprocess.run(["docker", "rm", "-f", CONTAINER], capture_output=True)


def echo_flow():
    """POST /echo gives its body back."""
    return base_flow() + [
        node("in", "http in", ["out"], url="/echo", method="post", upload=False),
        {**node("out", "http response", statusCode="", headers={}), "wires": []},
    ]


def bridge_flow(protocol, port, qos=0):
    """<protocol> in -> change -> <protocol> out."""
    if protocol == "mqtt":
        config = {"id": "c0", "type": "mqtt-broker", "name": "", "broker": "127.0.0.1", "port": str(port),
                  "clientid": "", "autoConnect": True, "usetls": False, "protocolVersion": "4", "keepalive": "60",
                  "cleansession": True}
        source = node("in", "mqtt in", ["mid"], topic="bench/in", qos=str(qos), datatype="utf8", broker="c0",
                      inputs=0, nl=False, rap=True, rh=0)
        sink = node("out", "mqtt out", topic="bench/out", qos=str(qos), retain="false", broker="c0")
        # `mqtt in` sets msg.topic and msg.qos: the flow must set its own topic.
        middle = node("mid", "change", ["out"], rules=[bench.set_rule("topic", "bench/out", "str")])
    elif protocol == "kafka":
        config = {"id": "c0", "type": "kafka-broker", "brokers": f"127.0.0.1:{port}"}
        source = node("in", "kafka in", ["mid"], topic="bench.in", broker="c0", datatype="utf8", group="bench",
                      offset="latest")
        sink, middle = node("out", "kafka out", topic="bench.out", broker="c0"), change("mid", ["out"])
    else:
        config = {"id": "c0", "type": "nats-server", "servers": f"127.0.0.1:{port}"}
        stream = {"mode": "jetstream", "stream": "bench_in", "durable": "bench", "deliver": "new"}
        source = node("in", "nats in", ["mid"], topic="bench.in", server="c0", datatype="utf8",
                      **(stream if protocol == "jetstream" else {}))
        sink = node("out", "nats out", topic="bench.out", server="c0",
                    mode="jetstream" if protocol == "jetstream" else "core")
        middle = change("mid", ["out"])
    return base_flow() + [config, source, middle, {**sink, "wires": []}]


def topics(protocol, direct=False):
    separator = "/" if protocol == "mqtt" else "."
    source = f"bench{separator}in"
    return ["--publish", source, "--subscribe", source if direct else f"bench{separator}out"]


def load(args, protocol, address, *options, duration=None):
    """Start the load generator. `.communicate()` gives its JSON line."""
    command = ["taskset", "-c", args.load_cpus, str(LOAD), protocol, "--server", address, "--warmup", str(args.warmup),
               "--duration", str(duration or args.duration), *map(str, options)]
    return subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)


def result(process):
    out, err = process.communicate()
    if process.returncode:
        raise RuntimeError(f"load generator: {err.strip()[-500:]}")
    return json.loads(out)


class Probe(threading.Thread):
    """Memory and CPU of the runtime during one load."""

    def __init__(self, server, period=1.0):
        super().__init__(daemon=True)
        self.server, self.period, self.done, self.pss = server, period, threading.Event(), []

    def __enter__(self):
        self.cpu, self.begin = proc_cpu_us(self.server.pid), time.monotonic()
        self.start()
        return self

    def run(self):
        while not self.done.wait(self.period):
            try:
                self.pss.append(round(proc_field(f"/proc/{self.server.pid}/smaps_rollup", "Pss") / 1024, 1))
            except OSError:
                return

    def __exit__(self, *_):
        self.done.set()
        self.join()

    def row(self, load_row):
        """The CPU covers the warm-up and the drain, thus it is divided by all the messages."""
        cpu = proc_cpu_us(self.server.pid) - self.cpu
        return {**load_row, "cpu_us": cpu / max(1, load_row["received"]),
                "server_cores": cpu / 1e6 / (time.monotonic() - self.begin), "max_pss_mib": max(self.pss, default=0),
                **self.server.memory()}


def measure(server, args, protocol, address, *options, **kwargs):
    with Probe(server) as probe:
        row = result(load(args, protocol, address, *options, **kwargs))
        return probe.row(row)


def start(runtime, flow, args):
    server = bench.Server(*runtime, flow, args.runtime_cpus)
    time.sleep(args.settle)  # the input nodes must have their subscription
    return server


# ---------------------------------------------------------------- scenarios


def http_rows(runtime, args):
    """S5 at scale."""
    for connections, size in ((1, 100), (100, 100), (1000, 100), (10000, 100), (100, 10_000), (20, 1_000_000)):
        def probe(connections=connections, size=size):
            with start(runtime, echo_flow(), args) as server:
                return measure(server, args, "http", f"127.0.0.1:{bench.PORT}", "--publish", "/echo",
                               "--connections", connections, "--size", size)
        yield "S5", f"http closed, {connections} conn, {size} B", probe


def bridge_rows(runtime, args, broker_name, protocol, qos_levels=(0,)):
    """S10 (MQTT), S14 (Kafka), S15 (NATS): `in` -> `change` -> `out`."""
    scenario = {"mqtt": "S10", "kafka": "S14"}.get(protocol, "S15")
    for qos in qos_levels:
        label = f"{protocol}{f' qos{qos}' if protocol == 'mqtt' else ''} on {broker_name}"
        cases = [("closed", size, 0) for size in (100, 10_000)] + [("open", 100, rate) for rate in args.rates]
        for kind, size, rate in cases:
            def probe(qos=qos, size=size, rate=rate):
                options = ["--size", size, "--rate", rate, "--qos", qos]
                with Broker(broker_name, args) as broker:
                    setup(args, protocol, broker)
                    if runtime is None:
                        return result(load(args, protocol, broker.address, *topics(protocol, True), *options))
                    with start(runtime, bridge_flow(protocol, broker.port, qos), args) as server:
                        return measure(server, args, protocol, broker.address, *topics(protocol), *options)
            yield scenario, f"{label}, {kind}{f' {rate}/s' if rate else ''}, {size} B", probe


def setup(args, protocol, broker):
    if protocol in ("kafka", "jetstream"):
        command = [str(LOAD), protocol, "--server", broker.address, *topics(protocol), "--setup"]
        subprocess.run(command, check=True, capture_output=True, text=True)


def overload_rows(runtime, args):
    """S9: the maximum M, then 1.5 M, then 0.5 M, on the same process."""
    def phases(server, protocol, address, *options):
        top = measure(server, args, protocol, address, *options)
        row = {"max_rate": top["rate"]}
        for name, factor in (("over", 1.5), ("after", 0.5)):
            rate = max(1, int(top["rate"] * factor))
            phase = measure(server, args, protocol, address, *options, "--rate", rate, duration=args.overload)
            row |= {f"{name}_{key}": phase[key] for key in ("rate", "lost", "errors", "duplicates", "p50_ms", "p99_ms",
                                                            "max_ms", "max_pss_mib")}
        return row | server.memory()

    def http():
        with start(runtime, echo_flow(), args) as server:
            return phases(server, "http", f"127.0.0.1:{bench.PORT}", "--publish", "/echo", "--connections", 100)

    def mqtt():
        with Broker("mosquitto", args) as broker, start(runtime, bridge_flow("mqtt", broker.port, 1), args) as server:
            return phases(server, "mqtt", broker.address, *topics("mqtt"), "--qos", 1)

    yield "S9", "overload http", http
    yield "S9", "overload mqtt qos1", mqtt


def cut_rows(runtime, args, brokers):
    """S16: the broker restarts in the middle of an Open load."""
    for broker_name, protocol, qos in brokers:
        def probe(broker_name=broker_name, protocol=protocol, qos=qos):
            with Broker(broker_name, args) as broker:
                setup(args, protocol, broker)
                with start(runtime, bridge_flow(protocol, broker.port, qos), args) as server, Probe(server) as probe:
                    process = load(args, protocol, broker.address, *topics(protocol), "--qos", qos, "--rate",
                                   args.cut_rate, "--drain", 30, duration=30)
                    time.sleep(args.warmup + 10)
                    subprocess.run(["docker", "restart", "-t", "2", CONTAINER], check=True, capture_output=True)
                    return probe.row(result(process))
        yield "S16", f"cut {protocol} qos{qos} on {broker_name}", probe


def soak_rows(runtime, args):
    """S13: a fixed rate for `--soak` minutes. The memory of each tenth of the run shows a leak."""
    def probe():
        with Broker("mosquitto", args) as broker, start(runtime, bridge_flow("mqtt", broker.port, 1), args) as server:
            with Probe(server, period=10) as probe:
                row = result(load(args, "mqtt", broker.address, *topics("mqtt"), "--qos", 1, "--rate", args.soak_rate,
                                  duration=args.soak * 60))
                row = probe.row(row)
            step = max(1, len(probe.pss) // 10)
            return row | {"pss_series_mib": [statistics.median(probe.pss[i:i + step])
                                             for i in range(0, len(probe.pss), step)]}
    yield "S13", f"soak mqtt qos1, {args.soak_rate}/s, {args.soak} min", probe


def scenarios(args, runtimes):
    """One list for each runtime: the same scenarios in the same order. `None` is the broker alone."""
    for name, binary in runtimes + [("broker", None)]:
        runtime = None if name == "broker" else (name, binary)
        rows = [*bridge_rows(runtime, args, "mosquitto", "mqtt", (0, 1, 2))]
        if name != "node-red":
            for broker_name in ("nisshi", "kafka"):
                rows += bridge_rows(runtime, args, broker_name, "kafka")
            rows += bridge_rows(runtime, args, "nats", "nats")
            rows += bridge_rows(runtime, args, "nats", "jetstream")
        if runtime:
            rows += http_rows(runtime, args)
            rows += overload_rows(runtime, args)
            cuts = [("mosquitto", "mqtt", 1)]
            if name != "node-red":
                cuts += [("kafka", "kafka", 0), ("nats", "jetstream", 0)]
            rows += cut_rows(runtime, args, cuts)
            if args.soak:
                rows += soak_rows(runtime, args)
        yield name, rows


def run(args):
    runtimes = ([] if args.no_node_red else [("node-red", None)]) + [tuple(item.split("=", 1)) for item in args.pnex]
    used = [bench.cpu_set(text) for text in (args.runtime_cpus, args.broker_cpus, args.load_cpus)]
    assert sum(map(len, used)) == len(set.union(*used)), "the three sets of cores must not share a core"
    os.sched_setaffinity(0, used[2])
    _, files = resource.getrlimit(resource.RLIMIT_NOFILE)
    resource.setrlimit(resource.RLIMIT_NOFILE, (files, files))  # S5 opens 10,000 connections
    by_key = defaultdict(list)
    for name, rows in scenarios(args, runtimes):
        for scenario, variant, probe in rows:
            if not args.only or scenario in args.only.split(","):
                by_key[scenario, variant].append((name, probe))
    with open(args.out, "a") as out:
        for repeat in range(args.repeat):
            for (scenario, variant), probes in by_key.items():
                if args.match and args.match not in variant or scenario == "S13" and repeat:
                    continue
                for name, probe in probes if repeat % 2 == 0 else reversed(probes):
                    row = {"scenario": scenario, "variant": variant, "runtime": name, "repeat": repeat, "at": int(time.time()),
                           "busy_before": wait_quiet(set.union(*used), timeout=args.quiet_timeout)}
                    try:
                        row |= probe()
                    except (RuntimeError, AssertionError, OSError, subprocess.SubprocessError) as e:
                        row["failed"] = f"{type(e).__name__}: {e} {getattr(e, 'stderr', '') or ''}"
                    out.write(json.dumps(row) + "\n")
                    out.flush()
                    brief = row.get("failed") or " ".join(
                        f"{key}={row[key]:.4g}" for key in ("rate", "lost", "p50_ms", "p99_ms", "cpu_us", "peak_mib")
                        if key in row)
                    print(repeat, scenario, variant, "|", name, "|", brief, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--pnex", action="append", default=[], metavar="NAME=BINARY")
    parser.add_argument("--no-node-red", action="store_true")
    parser.add_argument("--out", default="stream.jsonl")
    parser.add_argument("--report", metavar="JSONL", help="print the summary of a raw file and exit")
    parser.add_argument("--only", help="scenario ids, for example S10,S14")
    parser.add_argument("--match", help="keep only the variants that contain this text")
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--warmup", type=int, default=5)
    parser.add_argument("--duration", type=int, default=15)
    parser.add_argument("--settle", type=int, default=3, help="seconds between the start and the load")
    parser.add_argument("--rates", type=lambda text: [int(rate) for rate in text.split(",")], default=[1000, 10000],
                        help="msg/s of the Open loads")
    parser.add_argument("--overload", type=int, default=30, help="S9: seconds of each phase")
    parser.add_argument("--cut-rate", type=int, default=2000, help="S16: msg/s")
    parser.add_argument("--soak", type=int, default=0, help="S13: minutes, 0 for none")
    parser.add_argument("--soak-rate", type=int, default=2000, help="S13: msg/s")
    parser.add_argument("--memory-max", default="12G", help="limit for the bench and the runtime under test")
    parser.add_argument("--quiet-timeout", type=int, default=600)
    parser.add_argument("--runtime-cpus", default="0-3")
    parser.add_argument("--broker-cpus", default="4-7")
    parser.add_argument("--load-cpus", default="8-11")
    args = parser.parse_args()
    if args.report:
        bench.report(args.report)
        return
    bench.limit_memory(args.memory_max)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    run(args)


if __name__ == "__main__":
    main()
