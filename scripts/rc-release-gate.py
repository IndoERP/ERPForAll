#!/usr/bin/env python3
"""Fail-closed receipt, artifact and version gates for the normal-test RC workflow."""
import argparse
import hashlib
import json
import pathlib
import re
import sys

PACKAGES = frozenset((pathlib.Path(__file__).parent / "rc-packages.txt").read_text().split())
RECEIPT_KEYS = ("revision", "level", "verdict", "clean_tree", "scope", "finished_utc")
SHA = re.compile(r"[0-9a-f]{40}")
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
RC_REF = re.compile(r"refs/tags/v1\.0\.0-rc\.([1-9][0-9]*)")

def normal_receipt(r, revision):
    scope = r.get("scope") or {}
    return (
        r.get("revision") == revision
        and r.get("level") == "normal"
        and r.get("verdict") == "passed"
        and r.get("clean_tree") is True
        and scope.get("kind") == "packages"
        and isinstance(scope.get("packages"), list)
        and frozenset(scope["packages"]) == PACKAGES
    )

def select_receipt(root, revision):
    passed = []
    for p in root.rglob("receipt.json"):
        r = json.loads(p.read_text())
        if normal_receipt(r, revision):
            passed.append(r)
    if not passed:
        raise ValueError("Need a passing normal receipt for the exact clean revision and RC package set; advanced/full/basic do not qualify.")
    latest = max(passed, key=lambda r: r.get("finished_utc", ""))
    return {k: latest[k] for k in RECEIPT_KEYS if k in latest}

def file_names(revision):
    version = "1.0.0-rc.g" + revision[:12]
    base = f"erpforall-{version}"
    return version, {
        f"{base}-source.tar.gz",
        f"{base}-linux-amd64.tar.gz",
        f"{base}-linux-amd64.docker.tar.gz",
        "BUILD.json",
        "validation-receipt.json",
    }

def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for data in iter(lambda: f.read(1024 * 1024), b""):
            h.update(data)
    return h.hexdigest()

def verify_artifacts(root, revision):
    version, expected = file_names(revision)
    if {p.name for p in root.iterdir()} != expected | {"SHA256SUMS"}:
        raise ValueError("Candidate artifact file set does not match the exact revision.")
    for name in expected | {"SHA256SUMS"}:
        p = root / name
        if p.is_symlink() or not p.is_file():
            raise ValueError(f"Not a regular candidate file: {name}")
    sums = {}
    for line in (root / "SHA256SUMS").read_text().splitlines():
        m = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9._-]+)", line)
        if not m or m[2] in sums:
            raise ValueError("Invalid or duplicate checksum entry.")
        sums[m[2]] = m[1]
    if set(sums) != expected:
        raise ValueError("Checksum manifest does not cover exactly the candidate files.")
    for name, checksum in sums.items():
        if digest(root / name) != checksum:
            raise ValueError(f"Checksum mismatch: {name}")
    receipt = json.loads((root / "validation-receipt.json").read_text())
    if not normal_receipt(receipt, revision):
        raise ValueError("Publication needs a passing scoped normal receipt for this exact revision.")
    b = json.loads((root / "BUILD.json").read_text())
    required = {
        "source_revision": revision,
        "distribution_version": version,
        "status": "release-candidate-not-stable",
        "platform": "linux/amd64",
        "docker_image": f"ghcr.io/indoerp/erpforall:{version}",
        "rust_profile": "release",
        "runtime_smoke": "passed-no-database",
    }
    if any(b.get(k) != v for k, v in required.items()):
        raise ValueError("Build provenance does not match this RC.")
    image_id = b.get("docker_image_id", "")
    if not DIGEST.fullmatch(image_id):
        raise ValueError("Invalid Docker image ID.")
    return image_id

def next_tag(lines, revision):
    used = []
    for line in lines.splitlines():
        sha, ref = line.split()
        if ref == "refs/tags/v1.0.0":
            raise ValueError("v1.0.0 already exists; do not publish further v1.0 candidates automatically.")
        m = RC_REF.fullmatch(ref)
        if m:
            if sha == revision:
                raise ValueError(f"{ref} already points at this revision; inspect its release/draft before retrying. Never overwrite an RC.")
            used.append(int(m[1]))
    return f"v1.0.0-rc.{max(used, default=0) + 1}"

def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest="command", required=True)
    for command in ("receipt", "verify", "next-tag"):
        a = sub.add_parser(command)
        a.add_argument("path", type=pathlib.Path)
        a.add_argument("revision")
        if command == "receipt":
            a.add_argument("output", type=pathlib.Path)
    args = p.parse_args()
    if not SHA.fullmatch(args.revision):
        p.error("Expected a full source commit SHA.")
    try:
        if args.command == "receipt":
            args.output.write_text(json.dumps(select_receipt(args.path, args.revision), indent=2) + "\n")
        elif args.command == "verify":
            print(verify_artifacts(args.path, args.revision))
        else:
            print(next_tag(args.path.read_text(), args.revision))
    except (OSError, ValueError, TypeError, KeyError) as exc:
        p.exit(1, f"RC gate: {exc}\n")

if __name__ == "__main__":
    main()
