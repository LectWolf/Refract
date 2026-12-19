#!/usr/bin/env python3
"""Maintain the local write fence. The witness owns the cross-site lease."""

from datetime import datetime, timezone
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import urllib.request

from heartbeat import probe_database, probe_readiness

ROOT = Path('/data/refract')
LOCAL = ROOT / 'ha-witness'
STATE = Path('/run/refract-ha')
AUTHORITY = ROOT / 'ha/authority.json'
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
    with tmp.open('x') as handle:
        json.dump(document, handle)
    os.replace(tmp, path)


def authority(lease, ready):
    # Refract takes this file's wall-clock expiry for its HTTP gate. The
    # process fence independently uses CLOCK_BOOTTIME and the current boot ID.
    seconds = max(0, lease['deadline'] - boottime())
    expires = datetime.fromtimestamp(time.time() + seconds, timezone.utc).isoformat()
    save(AUTHORITY, dict(expires_at=expires, origin_local=lease['origin'] == lease['node'],
                         can_write=True, standby_available=ready))
    AUTHORITY.chmod(0o644)


def valid(lease):
    return lease.get('boot') == BOOT_ID and lease.get('deadline', 0) > boottime()


def running(container):
    return run('docker', 'inspect', '--format', '{{.State.Running}}', container, timeout=4) == 'true'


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
    if Path(configuration['standby_signal']).is_file():
        return
    try:
        fence_container('refract')
    finally:
        fence_container('refract-db')


def guard_configured():
    if run('systemctl', 'is-active', 'refract-ha-fence.timer', timeout=3) != 'active':
        return False
    containers = {}
    for container in ('refract', 'refract-db'):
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


def tick():
    config = read(LOCAL / 'config.json') | read(LOCAL / 'managed.json')
    node = config['node']
    guarded = guard_configured()
    if guarded and Path(config['standby_signal']).is_file():
        if not running('refract-db'):
            run('docker', 'start', 'refract-db', timeout=8)
        if not running('refract'):
            run('docker', 'start', 'refract', timeout=8)
    role, streaming = probe_database()
    report = dict(database=role, streaming=streaming, ready=probe_readiness(), guarded=guarded)
    request_started = boottime()
    current = send(config, report)
    reply = current.get('lease')
    if not guarded or current['mode'] != 'armed' or not reply or reply['owner'] != node:
        return
    # The local deadline is stricter than the witness deadline, even when
    # the response is delayed. A stale response cannot resurrect a lease.
    deadline = request_started + min(reply['remainingMs'] / 1000, 48)
    if deadline < boottime() + 10:
        return
    lease = dict(boot=BOOT_ID, node=node, deadline=deadline, origin=reply['origin'])
    with (STATE / 'fence.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        save(STATE / 'lease', lease)
        peer = current['nodes']['chicago' if node == 'japan' else 'japan']
        standby_available = bool(peer and peer['fresh'] and peer['streaming'] and peer['database'] == 'standby')
        authority(lease, standby_available)

    with (STATE / 'fence.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if deadline < boottime() + 33:
            return
        if not running('refract-db'):
            run('docker', 'start', 'refract-db', timeout=8)
        if node == 'chicago' and role == 'standby':
            # Reload Refract's in-memory state from the promoted database.
            if running('refract'):
                fence_container('refract')
            result = run('docker', 'exec', 'refract-db', 'psql', '-X', '-U', 'refract', '-d', 'refract',
                         '-Atqc', 'select pg_promote(true, 8)', timeout=10)
            if result != 't':
                return
        elif node == 'japan' and Path(config['standby_signal']).is_file():
            return
        if not valid(lease) or probe_database()[0] != 'primary':
            return
        if not running('refract'):
            run('docker', 'start', 'refract', timeout=8)
    if reply['origin'] != node:
        with urllib.request.urlopen('http://127.0.0.1:30415/healthz', timeout=4) as response:
            health = json.load(response)
        if health.get('pg_connected') and health.get('redis_connected') and valid(lease):
            report.update(database='primary', publish=True)
            send(config, report)


def main():
    STATE.mkdir(mode=0o700, exist_ok=True)
    if sys.argv[1] == 'fence':
        with (STATE / 'fence.lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            fence()
    else:
        tick()


if __name__ == '__main__':
    main()
