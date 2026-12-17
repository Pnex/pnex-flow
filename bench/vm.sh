#!/usr/bin/env bash
# Run the hard benchmarks (bench/stream.py) on a fresh Ubuntu 24.04 VM, x86-64, 12 vCPU.
#
#   bench/vm.sh start root@<ip> [options of stream.py]   send the sources, install, build, start the Run
#   bench/vm.sh log   root@<ip>                          follow the Run
#   bench/vm.sh fetch root@<ip>                          copy the results to bench/results/vm/
#
# The Run goes on when the SSH connection closes. `setup` and `run` are the steps on the VM.
set -euo pipefail
cd "$(dirname "$0")/.."
NODE_VERSION=v26.14.0 # as on the machine of the first benchmarks
DIR=pnex-flow

setup() {
    export DEBIAN_FRONTEND=noninteractive
    # The automatic updates use the CPU during the Run, and they hold the lock of apt after the first boot.
    systemctl disable --now apt-daily.timer apt-daily-upgrade.timer unattended-upgrades.service || true
    apt-get -o DPkg::Lock::Timeout=600 update -q
    apt-get -o DPkg::Lock::Timeout=600 install -yq build-essential cmake clang libclang-dev pkg-config libssl-dev curl git python3 xz-utils \
        docker.io dbus-user-session
    if [ "$(node -v 2>/dev/null)" != "$NODE_VERSION" ]; then
        local file="node-$NODE_VERSION-linux-x64.tar.xz" tmp
        tmp=$(mktemp -d)
        curl -fsSL -o "$tmp/$file" "https://nodejs.org/dist/$NODE_VERSION/$file"
        curl -fsSL "https://nodejs.org/dist/$NODE_VERSION/SHASUMS256.txt" | grep " $file\$" | (cd "$tmp" && sha256sum -c -)
        tar -xJf "$tmp/$file" -C /usr/local --strip-components=1
        rm -r "$tmp"
    fi
    [ -x "$HOME/.cargo/bin/cargo" ] || curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
    export PATH="$HOME/.cargo/bin:$PATH"
    # build.rs needs a commit. revision.txt has the real one.
    git rev-parse -q --verify HEAD > /dev/null 2>&1 || {
        git init -q
        git -c user.name=bench -c user.email=bench@localhost commit -q --allow-empty -m "Sources of the benchmark"
    }
    cargo build --release --features full
    cargo build --release --manifest-path bench/load/Cargo.toml
}

run() {
    mkdir -p out
    exec > out/run.log 2>&1 # not the journal: stream.py goes to its own systemd scope
    { date -u; uname -a; lscpu; free -m; node -v; cat revision.txt; sha256sum target/release/pnex-flow; } > out/machine.txt
    python3 bench/stream.py --pnex t1=target/release/pnex-flow --pnex "t4=target/release/pnex-flow --threads 4" \
        --out out/stream.jsonl "$@"
    python3 bench/stream.py --report out/stream.jsonl > out/report.txt
}

case "${1:-}" in
setup) setup ;;
run) run "${@:2}" ;;
start)
    host=$2
    args=$(printf ' %q' "${@:3}")
    [ $# -gt 2 ] || args=""
    revision=$(mktemp)
    { git rev-parse HEAD; git status --short; } > "$revision"
    ssh "$host" "mkdir -p $DIR && cat > $DIR/revision.txt" < "$revision"
    rm "$revision"
    # Without the npm packages, but with packages/node_modules: those are the sources of Node-RED.
    git ls-files -coz --exclude-standard | tar -cz --null --anchored --no-wildcards-match-slash \
        --exclude='3rd-party/*/node_modules' -T - | ssh "$host" "tar -xz -C $DIR"
    ssh "$host" "cd $DIR && bash bench/vm.sh setup && loginctl enable-linger \$(id -un) &&
        systemd-run --user --unit=pnex-bench --working-directory=\$PWD -p LimitNOFILE=infinity bash bench/vm.sh run$args"
    ;;
log) ssh -t "$2" "tail -n 50 -F $DIR/out/run.log" ;;
fetch)
    mkdir -p bench/results/vm
    scp -r "$2:$DIR/out/*" bench/results/vm/
    ;;
*)
    sed -n '2,9p' "$0"
    exit 2
    ;;
esac
