#!/usr/bin/env python3
"""Send production readiness and PostgreSQL role without modifying either."""

import json
import os
from pathlib import Path
import subprocess
import sys
import urllib.error
import urllib.request


def probe_database():
    query = """
        SELECT CASE WHEN pg_is_in_recovery() THEN 'standby' ELSE 'primary' END,
               EXISTS (SELECT 1 FROM pg_stat_wal_receiver WHERE status = 'streaming')
               OR EXISTS (SELECT 1 FROM pg_stat_replication WHERE state = 'streaming')
    """
    try:
        result = subprocess.run(
            ["docker", "exec", "refract-db", "psql", "-X", "-U", "refract", "-d",
             "refract", "-Atqc", query],
            capture_output=True, text=True, encoding="utf-8", timeout=4, check=True,
        )
        role, streaming = result.stdout.strip().split("|")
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
    role, streaming = probe_database()
    payload = {"database": role, "ready": probe_readiness(), "streaming": streaming}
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
