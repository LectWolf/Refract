#!/usr/bin/env python3
"""Send production readiness and PostgreSQL role without modifying either."""

import json
import os
from pathlib import Path
import subprocess
import sys
import urllib.error
import urllib.request


def shared_database(config):
    mode = config.get('database_mode', 'physical')
    if mode not in ('physical', 'logical'):
        raise ValueError('Unknown database_mode')
    return mode == 'logical'


def database_command(config):
    # Only the application database, never a server-wide PostgreSQL operation.
    container = 'postgresql' if shared_database(config) else 'refract-db'
    return ['docker', 'exec', container, 'psql', '-X', '-v', 'ON_ERROR_STOP=1',
            '-U', 'refract', '-d', 'refract', '-Atqc']


# Logical subscribers are writable PostgreSQL instances, so pg_is_in_recovery()
# alone cannot tell whether the application is permitted to take over.
LOGICAL_STATUS = """
    WITH incoming AS (
        SELECT oid, subname, subenabled FROM pg_subscription
        WHERE subdbid = (SELECT oid FROM pg_database WHERE datname = current_database())
    ), replica AS (
        SELECT * FROM incoming WHERE subname = 'refract_from_japan'
    )
    SELECT CASE
        WHEN pg_is_in_recovery() OR current_setting('server_version_num')::int / 10000 <> 19
            OR current_setting('transaction_read_only') <> 'off'
            OR EXISTS (SELECT FROM incoming WHERE subname <> 'refract_from_japan')
            OR NOT EXISTS (SELECT FROM refract_runtime_state WHERE state_key = 'runtime_v1')
            THEN 'unavailable'
        WHEN EXISTS (SELECT FROM replica WHERE subenabled) THEN
            CASE WHEN NOT EXISTS (
                SELECT FROM pg_class c
                WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
                  AND NOT c.relispartition AND c.relname <> '_sqlx_migrations'
                  AND NOT EXISTS (SELECT FROM pg_subscription_rel r JOIN replica s ON s.oid = r.srsubid
                                  WHERE r.srrelid = c.oid)
            ) AND NOT EXISTS (
                SELECT FROM pg_subscription_rel r JOIN replica s ON s.oid = r.srsubid
                WHERE r.srsubstate <> 'r'
            ) THEN 'standby' ELSE 'unavailable' END
        WHEN EXISTS (SELECT FROM pg_stat_subscription s JOIN replica r ON s.subid = r.oid
                     WHERE s.pid IS NOT NULL) THEN 'unavailable'
        ELSE 'primary' END,
        EXISTS (SELECT FROM pg_replication_slots WHERE slot_name = 'refract_chicago' AND active
                AND database = current_database() AND confirmed_flush_lsn IS NOT NULL)
        OR EXISTS (SELECT FROM pg_stat_subscription s JOIN replica r ON r.oid = s.subid
                WHERE r.subenabled AND s.pid IS NOT NULL AND s.relid IS NULL
                AND s.last_msg_receipt_time > now() - interval '45 seconds'
                AND s.received_lsn IS NOT NULL)
"""


def probe_database(config):
    query = """
        SELECT CASE WHEN pg_is_in_recovery() THEN 'standby' ELSE 'primary' END,
               EXISTS (SELECT 1 FROM pg_stat_wal_receiver WHERE status = 'streaming')
               OR EXISTS (SELECT 1 FROM pg_stat_replication WHERE state = 'streaming')
    """
    try:
        result = subprocess.run(
            [*database_command(config), LOGICAL_STATUS if shared_database(config) else query],
            capture_output=True, text=True, encoding="utf-8", timeout=4, check=True,
        )
        role, streaming = result.stdout.strip().split("|")
        if shared_database(config) and config['node'] == 'japan' and role == 'standby':
            return 'unavailable', False
        return role, streaming == "t"
    except (OSError, subprocess.SubprocessError, ValueError):
        return "unavailable", False


def probe_readiness():
    try:
        with urllib.request.urlopen("http://127.0.0.1:30415/readyz", timeout=3) as response:
            return response.status == 200
    except (OSError, urllib.error.URLError):
        return False


def main():
    configuration = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    managed = Path(sys.argv[1]).with_name('managed.json')
    if managed.is_file():
        configuration.update(json.loads(managed.read_text(encoding='utf-8')))
    role, streaming = probe_database(configuration)
    payload = dict(database=role, ready=probe_readiness(), streaming=streaming,
                   storage=configuration.get('database_mode', 'physical'))
    key = Path(os.environ["CREDENTIALS_DIRECTORY"], "witness-key").read_text().strip()
    request = urllib.request.Request(
        configuration["endpoint"], json.dumps(payload).encode(),
        {"Content-Type": "application/json", "Authorization": f"Bearer {key}",
         "User-Agent": "Refract-HA/1.0"},
    )
    try:
        with urllib.request.urlopen(request, timeout=6) as response:
            json.load(response)
    except urllib.error.HTTPError as error:
        print(f"Witness heartbeat failed (HTTP {error.code})", file=sys.stderr)
        return 1
    except (OSError, ValueError) as error:
        print(f"Witness heartbeat failed ({type(error).__name__})", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
