#!/bin/sh
# The servers of the tests, in Docker: `servers.sh up`, then `. target/pnex-c2/env`, then `cargo test`.
# `servers.sh down` removes them. All the names start with `pnex-c2-`, all the ports are on 127.0.0.1.
set -eu
root=$(cd "$(dirname "$0")/../../.." && pwd)
dir=$root/target/pnex-c2
names="postgres mysql mariadb redis mongodb dovecot mailpit"

down() {
    for name in $names; do docker rm -f -v "pnex-c2-$name" >/dev/null 2>&1 || true; done
}

run() { # name, port:port..., --, docker arguments
    name=$1; shift
    ports=
    while [ "$1" != -- ]; do ports="$ports -p 127.0.0.1:$1"; shift; done
    shift
    # shellcheck disable=SC2086
    docker run -d --name "pnex-c2-$name" $ports -v "$dir/certs:/certs:ro" "$@" >/dev/null
}

wait_for() { # name, command in the container
    name=$1; shift
    i=0
    until docker exec "pnex-c2-$name" "$@" >/dev/null 2>&1; do
        i=$((i + 1))
        [ $i -lt 90 ] || { echo "$name does not start" >&2; docker logs --tail 40 "pnex-c2-$name" >&2; exit 1; }
        sleep 1
    done
}

certificates() {
    mkdir -p "$dir/certs"
    cd "$dir/certs"
    openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj /CN=pnex-c2-ca -keyout ca.key -out ca.crt 2>/dev/null
    openssl req -newkey rsa:2048 -nodes -subj /CN=localhost -keyout server.key -out server.csr 2>/dev/null
    printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n' >ext
    openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 30 -extfile ext -out server.crt \
        2>/dev/null
    cat server.crt server.key >server.pem
    # Keys for a test on this machine only: the users of the containers must be able to read them.
    chmod 755 . && chmod 644 ./*
    cd "$root"
    echo 'auth_allow_cleartext = yes' >"$dir/dovecot.conf"
}

up() {
    down
    certificates
    run postgres 25432:5432 -- -e POSTGRES_USER=pnex -e POSTGRES_PASSWORD=secret -e POSTGRES_DB=test \
        --entrypoint sh postgres:18-alpine -c \
        'install -o postgres -m 600 /certs/server.key /tmp/server.key && exec docker-entrypoint.sh postgres \
         -c ssl=on -c ssl_cert_file=/certs/server.crt -c ssl_key_file=/tmp/server.key'
    run mysql 23306:3306 -- -e MYSQL_ROOT_PASSWORD=root -e MYSQL_USER=pnex -e MYSQL_PASSWORD=secret \
        -e MYSQL_DATABASE=test mysql:8.4 --ssl-ca=/certs/ca.crt --ssl-cert=/certs/server.crt --ssl-key=/certs/server.key
    run mariadb 23307:3306 -- -e MARIADB_ROOT_PASSWORD=root -e MARIADB_USER=pnex -e MARIADB_PASSWORD=secret \
        -e MARIADB_DATABASE=test mariadb:11.8
    run redis 26379:6379 26380:6380 -- redis:8-alpine redis-server --requirepass secret --port 6379 --tls-port 6380 \
        --tls-cert-file /certs/server.crt --tls-key-file /certs/server.key --tls-ca-cert-file /certs/ca.crt \
        --tls-auth-clients optional
    run mongodb 27018:27017 -- -e MONGO_INITDB_ROOT_USERNAME=pnex -e MONGO_INITDB_ROOT_PASSWORD=secret mongo:8 \
        --tlsMode preferTLS --tlsCertificateKeyFile /certs/server.pem --tlsCAFile /certs/ca.crt \
        --tlsAllowConnectionsWithoutCertificates
    run dovecot 21143:31143 21993:31993 -- -e USER_PASSWORD=secret \
        -v "$dir/certs/server.crt:/etc/dovecot/ssl/tls.crt:ro" -v "$dir/certs/server.key:/etc/dovecot/ssl/tls.key:ro" \
        -v "$dir/dovecot.conf:/etc/dovecot/conf.d/test.conf:ro" dovecot/dovecot:2.4.1
    run mailpit 21025:1025 28025:8025 -- -e MP_SMTP_AUTH=pnex:secret -e MP_SMTP_AUTH_ALLOW_INSECURE=true \
        -e MP_SMTP_TLS_CERT=/certs/server.crt -e MP_SMTP_TLS_KEY=/certs/server.key axllent/mailpit:latest
    # The entrypoints of the databases start a temporary server first: it does not listen on TCP.
    wait_for postgres pg_isready -h 127.0.0.1 -U pnex -d test
    wait_for mysql mysql -h127.0.0.1 -upnex -psecret -e 'select 1' test
    wait_for mariadb mariadb -h127.0.0.1 -upnex -psecret -e 'select 1' test
    wait_for redis redis-cli -a secret ping
    wait_for mongodb mongosh --quiet -u pnex -p secret --eval 'db.adminCommand("ping")'
    wait_for dovecot doveadm service status
    wait_for mailpit /mailpit readyz
    cat >"$dir/env" <<EOF
export PNEX_FLOW_TEST_POSTGRES=localhost:25432
export PNEX_FLOW_TEST_MYSQL=localhost:23306
export PNEX_FLOW_TEST_MARIADB=localhost:23307
export PNEX_FLOW_TEST_REDIS=localhost:26379
export PNEX_FLOW_TEST_REDIS_TLS=localhost:26380
export PNEX_FLOW_TEST_MONGODB=localhost:27018
export PNEX_FLOW_TEST_IMAP=localhost:21143
export PNEX_FLOW_TEST_IMAPS=localhost:21993
export PNEX_FLOW_TEST_SMTP=localhost:21025
export PNEX_FLOW_TEST_MAILPIT=localhost:28025
export PNEX_FLOW_TEST_CA=$dir/certs/ca.crt
export PNEX_FLOW_TEST_RESTART=pnex-c2-
EOF
    echo "ready: . $dir/env"
}

case ${1:-} in
up) up ;;
down) down ;;
*) echo "usage: $0 up|down" >&2; exit 2 ;;
esac
