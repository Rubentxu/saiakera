#!/usr/bin/env python3
"""Bytes manifest for a packaged Saiakera candidate (SAI-055).

Usage:
  python3 scripts/release-bytes-manifest.py [--dir DIR]

Reads the single saiakera-*.tar.gz archive and the external
SHA256SUMS produced by scripts/package-release.sh in DIR
(default: dist/release), verifies that the archive's sha256
matches the external sums entry, and writes bytes-manifest.json
next to the archive (schema saiakera.bytes-manifest.v1) with
per-file byte sizes and sha256 digests for every archive member,
plus the VERSION.json fields of the candidate. The same facts
are printed as plain lines for the run console.

Any inconsistency (zero or multiple archives, missing external
sums, digest mismatch, unreadable VERSION.json) exits nonzero:
the manifest is evidence, so it must never be produced from
bytes that were not actually read. This script never networks
and never publishes; the publish step consumes these digests.
"""

import argparse
import hashlib
import io
import json
import sys
import tarfile
from pathlib import Path


def sha256_stream(stream) -> str:
    digest = hashlib.sha256()
    while True:
        chunk = stream.read(1024 * 1024)
        if not chunk:
            break
        digest.update(chunk)
    return digest.hexdigest()


def sha256_file(path: Path) -> str:
    with open(path, "rb") as handle:
        return sha256_stream(handle)


def fail(message: str) -> None:
    print(f"bytes-manifest: {message}", file=sys.stderr)
    sys.exit(1)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dir", default="dist/release",
                        help="directory holding the candidate (default: dist/release)")
    args = parser.parse_args()
    directory = Path(args.dir)

    archives = sorted(directory.glob("saiakera-*.tar.gz"))
    if len(archives) != 1:
        fail(f"expected exactly one saiakera-*.tar.gz in {directory}, found {len(archives)}")
    archive = archives[0]
    sums_path = directory / "SHA256SUMS"
    if not sums_path.is_file():
        fail(f"missing external SHA256SUMS in {directory}")

    archive_sha = sha256_file(archive)
    external_lines = [line.split() for line in sums_path.read_text().splitlines() if line.split()]
    external_entries = {name: digest for digest, name in external_lines}
    if external_entries.get(archive.name) != archive_sha:
        fail(f"external SHA256SUMS entry for {archive.name} does not match the archive bytes")

    members = []
    version_payload = None
    with tarfile.open(archive, "r:gz") as tar:
        for member in tar.getmembers():
            if not member.isfile():
                continue
            extracted = tar.extractfile(member)
            if extracted is None:
                fail(f"cannot read archive member {member.name}")
            payload = extracted.read()
            entry = {
                "name": member.name,
                "bytes": len(payload),
                "sha256": hashlib.sha256(payload).hexdigest(),
            }
            members.append(entry)
            if member.name.endswith("/VERSION.json"):
                version_payload = json.loads(payload.decode("utf-8"))
    members.sort(key=lambda e: e["name"])
    if version_payload is None:
        fail("archive has no VERSION.json member")
    for field in ("version", "build_revision", "target", "features"):
        if field not in version_payload:
            fail(f"VERSION.json lacks field {field}")

    manifest = {
        "schema": "saiakera.bytes-manifest.v1",
        "archive": {
            "name": archive.name,
            "bytes": archive.stat().st_size,
            "sha256": archive_sha,
        },
        "external_sha256sums": {
            "name": sums_path.name,
            "bytes": sums_path.stat().st_size,
            "sha256": sha256_file(sums_path),
        },
        "version": {
            "version": version_payload["version"],
            "build_revision": version_payload["build_revision"],
            "target": version_payload["target"],
            "features": version_payload["features"],
        },
        "members": members,
    }
    out_path = directory / "bytes-manifest.json"
    out_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")

    print(f"archive: {archive}")
    print(f"archive_bytes: {manifest['archive']['bytes']}")
    print(f"archive_sha256: {archive_sha}")
    print(f"external_sha256sums_sha256: {manifest['external_sha256sums']['sha256']}")
    print(f"build_revision: {version_payload['build_revision']}")
    print(f"members: {len(members)}")
    for entry in members:
        print(f"member: {entry['bytes']} {entry['sha256']} {entry['name']}")
    print(f"bytes_manifest: {out_path}")


if __name__ == "__main__":
    main()
