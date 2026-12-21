#!/bin/sh
set -eu

# Use disposable databases to verify PostgreSQL 19 promotion and rejoin.
# No ports are published. Run with the image built from deploy/ha/Dockerfile.
image=${1:-refract-ha-validation:pg19}
prefix="refract-ha-test-$$"
monitor="$prefix-monitor"
japan="$prefix-japan"
chicago="$prefix-chicago"
monitor_uri="postgres://autoctl_node@$monitor:5432/pg_auto_failover?sslmode=require"

cleanup() {
    docker rm -fv "$japan" "$chicago" "$monitor" >/dev/null 2>&1 || :
    docker network rm "$prefix" >/dev/null 2>&1 || :
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

sql() {
    docker exec "$1" psql -X -v ON_ERROR_STOP=1 -d postgres -Atqc "$2"
}

is_primary() {
    [ "$(sql "$1" "select not pg_is_in_recovery() and current_setting('transaction_read_only') = 'off'" 2>/dev/null)" = t ]
}

await() {
    label=$1
    attempts=$2
    shift 2
    while ! "$@"; do
        attempts=$((attempts - 1))
        if [ "$attempts" -eq 0 ]; then
            printf 'Timed out: %s\n' "$label" >&2
            for container in "$monitor" "$japan" "$chicago"; do
                docker logs --tail 12 "$container" >&2 || :
            done
            return 1
        fi
        sleep 2
    done
    printf '%s\n' "$label"
}

in_sync() {
    docker exec "$monitor" psql -X -v ON_ERROR_STOP=1 -d pg_auto_failover -Atqc \
        "select count(*) = 2 from pgautofailover.node where reportedstate in ('primary', 'secondary') and reportedstate = goalstate" 2>/dev/null | grep -qx t
}

launch_data() {
    docker run -d --name "$1" --hostname "$1" --network "$prefix" "$image" \
        create postgres --run --name "$1" --hostname "$1" --monitor "$monitor_uri" \
        --auth trust --ssl-self-signed --candidate-priority "$2" >/dev/null
}

docker network create --internal "$prefix" >/dev/null
docker run -d --name "$monitor" --hostname "$monitor" --network "$prefix" "$image" \
    create monitor --run --hostname "$monitor" --auth trust --ssl-self-signed >/dev/null
await 'Monitor ready' 25 is_primary "$monitor"
launch_data "$japan" 100
await 'Japan accepts writes' 35 is_primary "$japan"
launch_data "$chicago" 50
await 'Chicago is streaming from Japan' 45 in_sync

sql "$japan" "create table if not exists failover_fixture (id integer primary key); insert into failover_fixture values (1)"
docker stop -t 10 "$japan" >/dev/null
await 'Chicago automatically promoted after Japan stopped' 85 is_primary "$chicago"
[ "$(sql "$chicago" 'select count(*) from failover_fixture where id = 1')" = 1 ]
sql "$chicago" "insert into failover_fixture values (2)"

docker start "$japan" >/dev/null
await 'Japan rejoined as a replica' 60 in_sync
[ "$(sql "$japan" 'select pg_is_in_recovery()')" = t ]
[ "$(sql "$japan" 'select count(*) from failover_fixture')" = 2 ]
docker exec "$monitor" pg_autoctl perform switchover --pgdata /var/lib/refract-ha/pgdata
await 'Japan accepts writes again' 60 is_primary "$japan"
await 'Chicago rejoined as a replica' 60 in_sync
[ "$(sql "$chicago" 'select pg_is_in_recovery()')" = t ]
[ "$(sql "$japan" 'select count(*) from failover_fixture')" = 2 ]
printf 'Both committed rows survived failover and switchover.\n'
