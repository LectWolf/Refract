#!/usr/bin/env python3
"""Maintain the local write fence. The witness owns the cross-site lease."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import fcntl
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import time
import urllib.request
import uuid

from heartbeat import database_command, probe_database, probe_readiness, shared_database

ROOT = Path('/data/refract')
LOCAL = ROOT / 'ha-witness'
STATE = Path('/run/refract-ha')
AUTHORITY = ROOT / 'ha/authority.json'
QUEUE = Path('/opt/1panel/www/.refract-rollout')
BOOT_ID = Path('/proc/sys/kernel/random/boot_id').read_text().strip()


def boottime():
    return time.clock_gettime(time.CLOCK_BOOTTIME)


def run(*command, timeout=8):
    return subprocess.check_output(command, text=True, timeout=timeout).strip()


def read(path):
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return {}


def save(path, document):
    tmp = path.with_name(f'.{path.name}.{os.getpid()}')
    try:
        with tmp.open('x') as handle:
            json.dump(document, handle)
        if path in (AUTHORITY, QUEUE):
            tmp.chmod(0o644)
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)


def authority(lease, ready):
    # Refract takes this file's wall-clock expiry for its HTTP gate. The
    # process fence independently uses CLOCK_BOOTTIME and the current boot ID.
    seconds = max(0, lease['deadline'] - boottime())
    expires = datetime.fromtimestamp(time.time() + seconds, timezone.utc).isoformat()
    local = lease['origin'] == lease['node']
    document = dict(expires_at=expires, origin_local=local, can_write=True, standby_available=ready)
    request = read(ROOT / 'ha/resume-request.json')
    if local and request:
        try:
            if datetime.fromisoformat(request['expires_at'].replace('Z', '+00:00')).timestamp() > time.time():
                document['resumed_request_id'] = str(uuid.UUID(request['id']))
        except (ValueError, TypeError, KeyError, AttributeError):
            pass
    save(AUTHORITY, document)


def valid(lease):
    return lease.get('boot') == BOOT_ID and lease.get('deadline', 0) > boottime()


def running(container):
    return run('docker', 'inspect', '--format', '{{.State.Running}}', container, timeout=4) == 'true'


@contextmanager
def try_lock(path, mode):
    with path.open('a') as lock:
        try:
            fcntl.flock(lock, mode | fcntl.LOCK_NB)
        except BlockingIOError:
            yield False
        else:
            yield True


def start_application():
    with try_lock(STATE / 'app-maintenance.lock', fcntl.LOCK_SH) as allowed:
        if allowed and not running('refract'):
            run('docker', 'start', 'refract')


def cgroup_for(container):
    try:
        ident = run('docker', 'inspect', '--format', '{{.Id}}', container, timeout=4)
    except (OSError, subprocess.SubprocessError):
        ident = read(STATE / 'containers').get(container, '')
    if len(ident) != 64 or any(c not in '0123456789abcdef' for c in ident):
        raise RuntimeError('unexpected container ID')
    return Path('/sys/fs/cgroup/system.slice') / f'docker-{ident}.scope/cgroup.kill'


def fence_container(container):
    # Kill the cgroup even when an active process holds a database connection.
    # Docker restart policies are disabled by the installer and verified by the agent.
    group = cgroup_for(container)
    try:
        group.write_text('1')
    except FileNotFoundError:
        if running(container):
            raise RuntimeError(f'{container} is outside its expected cgroup')


def fence():
    configuration = read(LOCAL / 'managed.json')
    if not configuration:
        return
    lease = read(STATE / 'lease')
    if valid(lease):
        return
    AUTHORITY.unlink(missing_ok=True)
    if shared_database(configuration):
        # Only the active site runs the gateway. Never stop a shared database.
        fence_container('refract')
        return
    if Path(configuration['standby_signal']).is_file():
        return
    try:
        fence_container('refract')
    finally:
        fence_container('refract-db')


def guard_configured(config):
    if run('systemctl', 'is-active', 'refract-ha-fence.timer', timeout=3) != 'active':
        return False
    containers = {}
    targets = ('refract',) if shared_database(config) else ('refract', 'refract-db')
    for container in targets:
        ident, policy = run('docker', 'inspect', '--format', '{{.Id}}|{{.HostConfig.RestartPolicy.Name}}',
                            container, timeout=4).split('|')
        if policy not in ('', 'no'):
            return False
        containers[container] = ident
    save(STATE / 'containers', containers)
    return True


def send(config, report):
    key = Path(os.environ['CREDENTIALS_DIRECTORY'], 'witness-key').read_text().strip()
    req = urllib.request.Request(
        config['endpoint'], json.dumps(report).encode(),
        {'Content-Type': 'application/json', 'Authorization': f'Bearer {key}',
         'User-Agent': 'Refract-HA/1.0'},
    )
    with urllib.request.urlopen(req, timeout=9) as response:
        return json.load(response)


def maintain_replica_partitions(config):
    # DDL does not travel with the publication. Keep future partitions ready
    # so a promoted node never has to move rows out of the default partition.
    stamp = STATE / 'partition-day'
    today = datetime.now(timezone.utc).date().isoformat()
    if read(stamp) == today:
        return
    query = """
        SET lock_timeout = '1s';
        SET statement_timeout = '4s';
        SET time zone 'UTC';
        DO $partitions$
        DECLARE
            d date;
            part text;
            days integer;
        BEGIN
            SELECT greatest(1, coalesce((SELECT value::integer FROM system_settings
                WHERE key='log_retention_days'), 30)) INTO days;
            FOR i IN 0..8 LOOP
                d := current_date + i;
                EXECUTE format('CREATE TABLE IF NOT EXISTS %I PARTITION OF request_logs FOR VALUES FROM (%L) TO (%L)',
                    'request_logs_' || to_char(d,'YYYYMMDD'), d, d+1);
            END LOOP;
            FOR part IN SELECT relname FROM pg_class JOIN pg_inherits ON inhrelid=pg_class.oid
                WHERE inhparent='public.request_logs'::regclass AND relnamespace='public'::regnamespace
                AND relname ~ '^request_logs_[0-9]{8}$'
                AND relname < 'request_logs_' || to_char(current_date-days,'YYYYMMDD')
            LOOP
                EXECUTE format('DROP TABLE public.%I', part);
            END LOOP;
        END $partitions$;
    """
    run(*database_command(config), query, timeout=6)
    save(stamp, today)


def tick():
    config = read(LOCAL / 'config.json') | read(LOCAL / 'managed.json')
    node = config['node']
    shared = shared_database(config)
    guarded = guard_configured(config)
    if guarded and not shared and Path(config['standby_signal']).is_file():
        if not running('refract-db'):
            run('docker', 'start', 'refract-db', timeout=8)
        start_application()
    role, streaming = probe_database(config)
    with try_lock(STATE / 'app-maintenance.lock', fcntl.LOCK_SH) as available:
        maintenance = not available
    report = dict(database=role, streaming=streaming, ready=probe_readiness(), guarded=guarded,
                  storage='logical' if shared else 'physical', maintenance=maintenance)
    request_started = boottime()
    current = send(config, report)
    reply = current.get('lease')
    if not guarded or current['mode'] != 'armed' or not reply or reply['owner'] != node:
        if (guarded and shared and role == 'standby' and streaming and not maintenance
                and reply and reply['owner'] != node):
            maintain_replica_partitions(config)
        return
    # The local deadline is stricter than the witness deadline, even when
    # the response is delayed. A stale response cannot resurrect a lease.
    deadline = request_started + min(reply['remainingMs'] / 1000, 48)
    if deadline < boottime() + 10:
        return
    lease = dict(boot=BOOT_ID, node=node, deadline=deadline, origin=reply['origin'],
                 generation=reply['generation'])
    with (STATE / 'fence.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        previous = read(STATE / 'lease')
        if (deadline < boottime() + 10 or previous.get('generation', 0) > reply['generation']
                or (valid(previous) and previous['deadline'] >= deadline)):
            return
        peer = current['nodes']['chicago' if node == 'japan' else 'japan']
        standby_available = bool(peer and peer['fresh'] and peer['guarded']
                                 and peer.get('storage', 'physical') == report['storage']
                                 and peer['streaming'] and peer['database'] == 'standby')
        if not shared and not running('refract-db'):
            run('docker', 'start', 'refract-db', timeout=8)
            # The database may still be recovering. Keep its local fence alive
            # while the witness grants this node the lease, without serving traffic.
            save(STATE / 'lease', lease)
            role, _ = probe_database(config)
        if node == 'chicago' and role == 'standby':
            if maintenance or deadline < boottime() + 33:
                return
            AUTHORITY.unlink(missing_ok=True)
            if running('refract'):
                fence_container('refract')
            if shared:
                if probe_database(config)[0] != 'standby':
                    return
                run(*database_command(config), 'ALTER SUBSCRIPTION refract_from_japan DISABLE', timeout=8)
            elif run(*database_command(config), 'SELECT pg_promote(true, 8)', timeout=10) != 't':
                return
            role, _ = probe_database(config)
        if role != 'primary' or deadline < boottime() + 10:
            return
        save(STATE / 'lease', lease)
        authority(lease, standby_available)
        start_application()
    if reply['origin'] != node and not maintenance:
        with urllib.request.urlopen('http://127.0.0.1:30415/healthz', timeout=4) as response:
            health = json.load(response)
        if (health.get('pg_connected') and health.get('redis_connected') and valid(lease)
                and lease['deadline'] > boottime() + 12):
            report.update(database='primary', publish=True, generation=reply['generation'])
            confirmed = send(config, report).get('lease')
            if (confirmed and confirmed['owner'] == node and confirmed['origin'] == node
                    and confirmed['generation'] == lease['generation']):
                with (STATE / 'fence.lock').open('a') as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX)
                    if valid(lease) and read(STATE / 'lease') == lease:
                        lease['origin'] = node
                        save(STATE / 'lease', lease)
                        authority(lease, standby_available)


def require_local_primary(minimum_lease=15):
    config = read(LOCAL / 'managed.json')
    if not config.get('node') or not guard_configured(config) or probe_database(config)[0] != 'primary':
        raise RuntimeError('Expected the active origin with a valid write lease and writable database')
    lease = read(STATE / 'lease')
    if (not valid(lease) or lease.get('node') != config['node'] or lease.get('origin') != config['node']
            or lease['deadline'] - boottime() < minimum_lease):
        raise RuntimeError('Expected the active origin with a valid write lease and writable database')


def resume_application():
    # The agent starts the application only while this node still owns the lease.
    subprocess.run(['systemctl', 'start', '--no-block', 'refract-ha-lease.service'], check=False)
    deadline = boottime() + 35
    while boottime() < deadline:
        if probe_readiness():
            return True
        time.sleep(1)
    return False


def maintain_database(sql, drain_seconds):
    with try_lock(ROOT / '.deployment.lock', fcntl.LOCK_EX) as deploying:
        if not deploying:
            raise RuntimeError('Another deployment or maintenance command is running')
        stopped_for_maintenance = False
        try:
            # Only inhibit app startup. Lease renewal and the expiry fence remain active.
            with try_lock(STATE / 'app-maintenance.lock', fcntl.LOCK_EX) as locked:
                if not locked:
                    raise RuntimeError('Application startup or maintenance is in progress')
                require_local_primary()
                if not running('refract') or not probe_readiness():
                    raise RuntimeError('Expected a ready Refract application before maintenance')

                stopped_for_maintenance = True
                run('docker', 'stop', f'--timeout={drain_seconds}', 'refract', timeout=drain_seconds + 10)
                status = run('docker', 'inspect', '--format',
                             '{{.State.Running}}|{{.State.ExitCode}}|{{.State.OOMKilled}}', 'refract')
                if status != 'false|0|false':
                    raise RuntimeError(f'Refract did not exit gracefully ({status}); SQL was skipped')
                require_local_primary()
                command = database_command(read(LOCAL / 'managed.json'))
                subprocess.run(
                    ['docker', 'exec', '-i', '-e', 'PGOPTIONS=-c transaction_timeout=10000 -c lock_timeout=4000',
                     *command[2:-1],
                     '--single-transaction', '--file=-'],
                    stdin=sql, check=True,
                )
        finally:
            if stopped_for_maintenance:
                maintenance_failed = sys.exc_info()[0] is not None
                if not resume_application():
                    message = 'Refract did not become ready after maintenance; check the lease agent and /readyz'
                    if not maintenance_failed:
                        raise RuntimeError(f'SQL completed successfully. {message}')
                    print(message, file=sys.stderr)


def compose(image, *args, timeout=25):
    files = ['-f', 'docker-compose.yml']
    if shared_database(read(LOCAL / 'managed.json')) and (ROOT / 'docker-compose.external.yml').is_file():
        files.extend(['-f', 'docker-compose.external.yml'])
    return subprocess.check_output(
        ['docker', 'compose', *files, *args], cwd=ROOT, text=True,
        env={**os.environ, 'REFRACT_IMAGE': image}, timeout=timeout,
    ).strip()


def replace_gateway(image):
    # Creating a stopped container allows a fresh lease check before startup.
    compose(image, 'up', '--no-start', '--no-deps', '--force-recreate', '--pull', 'never', 'refract')
    require_local_primary(minimum_lease=10)
    run('docker', 'start', 'refract')
    deadline = boottime() + 20
    while boottime() < deadline:
        if probe_readiness():
            return
        time.sleep(0.35)
    raise RuntimeError('Refract failed readiness after replacement')


def rollout(image):
    if not re.fullmatch(r'ghcr[.]io/lectwolf/refract:v[0-9]+(?:[.][0-9]+){2,3}', image):
        raise ValueError('Expected a versioned Refract release image')
    with try_lock(ROOT / '.deployment.lock', fcntl.LOCK_EX) as deploying:
        if not deploying:
            raise RuntimeError('Another deployment or maintenance command is running')
        require_local_primary()
        previous = run('docker', 'inspect', '--format', '{{.Config.Image}}', 'refract')
        if previous == image and probe_readiness():
            persist_image(image)
            return
        # Keep network downloads and config validation outside the interruption window.
        config = json.loads(compose(image, 'config', '--format', 'json'))['services']['refract']
        if (config.get('image') != image or config.get('container_name') != 'refract'
                or config.get('restart') != 'no' or config.get('stop_signal') != 'SIGINT'):
            raise RuntimeError('Unexpected Refract service configuration')
        current = json.loads(run('docker', 'inspect', '--format', '{{json .Config.Env}}', 'refract'))
        active_env = dict(item.split('=', 1) for item in current if '=' in item)
        for field in ('DATABASE_URL', 'REDIS_URL', 'REFRACT_HA_CONTROL_DIR'):
            if not active_env.get(field) or config['environment'].get(field) != active_env[field]:
                raise RuntimeError(f'{field} changed; use the storage migration instead of rollout')
        running_mounts = json.loads(run('docker', 'inspect', '--format', '{{json .Mounts}}', 'refract'))
        existing = {m['Destination']: m['Source'] for m in running_mounts}
        planned = {m['target']: m.get('source') for m in config.get('volumes', [])}
        for target in ('/app/data', active_env['REFRACT_HA_CONTROL_DIR']):
            if not existing.get(target) or existing[target] != planned.get(target):
                raise RuntimeError(f'Mount changed for {target}; aborting application-only rollout')
        compose(image, 'pull', 'refract', timeout=600)
        run('docker', 'image', 'inspect', '--format', '{{.Id}}', previous)
        with try_lock(STATE / 'app-maintenance.lock', fcntl.LOCK_EX) as locked:
            if not locked or not probe_readiness():
                raise RuntimeError('Expected a ready, idle deployment controller')
            require_local_primary()
            save(QUEUE, int(time.time()) + 90)
            try:
                run('docker', 'stop', '--timeout=30', 'refract', timeout=40)
                try:
                    require_local_primary(minimum_lease=10)
                    replace_gateway(image)
                except Exception:
                    # Never start an old writer if authority was revoked during the update.
                    lease = read(STATE / 'lease')
                    if valid(lease) and lease['origin'] == lease['node']:
                        replace_gateway(previous)
                    raise
                persist_image(image)
            finally:
                QUEUE.unlink(missing_ok=True)


def persist_image(image):
    path = ROOT / '.env'
    old = path.read_text()
    lines = old.splitlines()
    lines = [line for line in lines if not re.match(r'^\s*(?:export\s+)?REFRACT_IMAGE\s*=', line)]
    lines.append('REFRACT_IMAGE=' + image)
    tmp = path.with_name(f'.env.rollout-{os.getpid()}')
    try:
        with os.fdopen(os.open(tmp, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), 'w') as handle:
            handle.write('\n'.join(lines) + '\n')
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('tick')
    commands.add_parser('fence')
    commands.add_parser('rollout', help='Update the active gateway with a 30-second drain').add_argument('image')
    maintenance = commands.add_parser('maintain-db', help='Run reviewed SQL while Refract is stopped')
    maintenance.add_argument('sql_file', type=Path)
    maintenance.add_argument('--drain-seconds', type=int, choices=range(1, 31), default=30, metavar='1-30')
    args = parser.parse_args()
    STATE.mkdir(mode=0o700, exist_ok=True)
    if args.command == 'fence':
        with (STATE / 'fence.lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            fence()
    elif args.command == 'tick':
        tick()
    elif args.command == 'rollout':
        rollout(args.image)
    else:
        with args.sql_file.open('rb') as sql:
            maintain_database(sql, args.drain_seconds)


if __name__ == '__main__':
    main()
