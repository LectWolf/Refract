#!/usr/bin/env python3
"""Publish the quota from the Antigravity CLI session of the current OS user."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import uuid


def read_quota(executable):
    result = subprocess.run(
        [executable, "usage", "--json"],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        timeout=20,
        check=True,
    )
    if len(result.stdout) > 256 * 1024:
        raise ValueError("Antigravity CLI returned an oversized quota response")
    for candidate in (result.stdout, *result.stdout.splitlines()):
        try:
            reply = json.loads(candidate)
        except (ValueError, UnicodeError):
            continue
        if not isinstance(reply, dict) or reply.get("status") != "SUCCESS":
            continue
        command = reply.get("command")
        if isinstance(command, dict) and command.get("name") == "usage":
            data = command.get("data")
            if isinstance(data, dict) and isinstance(data.get("groups"), list):
                groups = []
                for group in data["groups"]:
                    buckets = [
                        {
                            key: bucket[key]
                            for key in ("id", "name", "window", "remaining_fraction", "reset_time", "disabled")
                            if key in bucket
                        }
                        for bucket in group["buckets"]
                    ]
                    groups.append({"name": group["name"], "buckets": buckets})
                return {"status": "SUCCESS", "command": {"name": "usage", "data": {"groups": groups}}}
    raise ValueError("Antigravity CLI did not return a quota response. Check its Google sign-in.")


def publish_quota(directory, account_id, snapshot):
    destination = directory / f"{account_id}.json"
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=directory, delete=False) as file:
            temporary = Path(file.name)
            json.dump(snapshot, file, ensure_ascii=False, allow_nan=False)
        if os.name == "posix":
            temporary.chmod(0o640)
        temporary.replace(destination)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--account-id", required=True, type=uuid.UUID, help="Refract account UUID")
    parser.add_argument("--directory", required=True, type=Path, help="Quota snapshot directory")
    parser.add_argument("--agy", default="agy", help="Official Antigravity CLI executable")
    args = parser.parse_args()
    try:
        publish_quota(args.directory, args.account_id, read_quota(args.agy))
    except (OSError, subprocess.SubprocessError, KeyError, TypeError, ValueError) as error:
        parser.exit(1, f"Could not export quota: {error}\n")


if __name__ == "__main__":
    main()
