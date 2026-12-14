"""Forward safe, revisioned job changes to a trusted HTTPS callback on the client."""
from __future__ import annotations

import argparse
import hashlib
import hmac
import json
import os
import sqlite3
import time
from urllib.parse import urlsplit

import httpx

from .client import Client
from ._protocol import identity


def changes(client, sandbox=None):
    cursor = None
    while True:
        page = client.jobs(sandbox, after=cursor)
        for job in page["items"]:
            sid = identity(job["sandbox_id"])
            if sandbox and sid != sandbox:
                raise ValueError("unexpected job scope")
            yield {"job_id": identity(job["id"]), "sandbox_id": sid, "phase": job["phase"],
                   "revision": int(job["revision"]), "completed": int(job["completed"]),
                   "elapsed_ms": int(job["elapsed_ms"])}
        after = page.get("next_cursor")
        if not after:
            return
        if cursor and after <= cursor:
            raise ValueError("invalid job cursor")
        cursor = identity(after)


def deliver(client, destination, secret, db, http, *, sandbox=None):
    url = urlsplit(destination)
    if (url.scheme != "https" or not url.hostname or url.username is not None or
            url.password is not None or url.fragment or len(secret) < 32):
        raise ValueError("provide an HTTPS destination and a separate signing key of at least 32 bytes")
    db.execute("CREATE TABLE IF NOT EXISTS deliveries (identity TEXT PRIMARY KEY, revision INTEGER NOT NULL)")
    sent = 0
    for event in changes(client, sandbox):
        key = hashlib.sha256((destination + "/" + event["job_id"]).encode()).hexdigest()
        prior = db.execute("SELECT revision FROM deliveries WHERE identity=?", (key,)).fetchone()
        if prior and prior[0] >= event["revision"]:
            continue
        body = json.dumps(event, separators=(",", ":"), sort_keys=True).encode()
        timestamp = str(int(time.time()))
        sig = hmac.new(secret, timestamp.encode() + b"." + body, hashlib.sha256).hexdigest()
        with http.stream("POST", destination, content=body, follow_redirects=False, headers={
                "Content-Type": "application/json", "X-GoldenHoop-Time": timestamp,
                "X-GoldenHoop-Signature": "sha256=" + sig,
                "Idempotency-Key": key + "-" + str(event["revision"])}) as response:
            if not 200 <= response.status_code < 300:
                raise RuntimeError(f"callback returned HTTP {response.status_code}")
        with db:
            db.execute("INSERT INTO deliveries VALUES (?,?) ON CONFLICT(identity) DO UPDATE SET revision=max(revision,excluded.revision)",
                       (key, event["revision"]))
        sent += 1
    return sent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checkpoint", required=True)
    parser.add_argument("--sandbox")
    parser.add_argument("--once", action="store_true")
    parser.add_argument("--interval", type=int, default=10, choices=range(2, 301), metavar="2..300")
    args = parser.parse_args()
    secret = os.environ["GOLDENHOOP_WEBHOOK_SECRET"].encode()
    if secret == os.environ["GOLDENHOOP_API_TOKEN"].encode():
        raise ValueError("use an independent webhook secret")
    dest = os.environ["GOLDENHOOP_WEBHOOK_URL"]
    db = sqlite3.connect(args.checkpoint)
    try:
        with Client.from_env() as client, httpx.Client(trust_env=False, timeout=10) as http:
            while True:
                try:
                    print(json.dumps({"delivered":deliver(client, dest, secret, db, http, sandbox=args.sandbox)}), flush=True)
                except (httpx.HTTPError, RuntimeError) as err:
                    if args.once:
                        raise SystemExit("callback delivery failed, checkpoint retained") from None
                    print(json.dumps({"retry":type(err).__name__}), flush=True)
                if args.once:
                    return
                time.sleep(args.interval)
    finally:
        db.close()


if __name__ == "__main__":
    main()
