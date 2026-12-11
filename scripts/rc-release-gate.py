#!/usr/bin/env python3
"""Fail-closed receipt, artifact and version gates for the normal-test RC workflow."""
import argparse
import hashlib
import json
import pathlib
import re
import sys
import tarfile

PACKAGES = frozenset((pathlib.Path(__file__).parent / "rc-packages.txt").read_text().split())
RECEIPT_KEYS = ("revision", "level", "verdict", "clean_tree", "scope", "finished_utc")
SHA = re.compile(r"[0-9a-f]{40}")
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
RC_REF = re.compile(r"refs/tags/v1\.0\.0-rc\.([1-9][0-9]*)")
CONFIG = re.compile(r"blobs/sha256/([0-9a-f]{64})")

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

def image_config(stream):
    """The config digest of a saved image. `docker image inspect` gives it as the image ID only in
    Docker's classic image store; the containerd store gives the manifest digest, so the ID of one
    image differs between two hosts. Both stores name the same config in a saved image."""
    entries = None
    with tarfile.open(fileobj=stream, mode="r|*") as archive:
        for member in archive:  # to the end: a piped `docker image save` must not be cut off
            if member.name == "manifest.json":
                entries = json.load(archive.extractfile(member))
    if not isinstance(entries, list) or len(entries) != 1 or not isinstance(entries[0], dict):
        raise ValueError("Saved image does not describe exactly one image.")
    m = CONFIG.fullmatch(str(entries[0].get("Config", "")))
    if not m:
        raise ValueError("Saved image names no config digest.")
    return "sha256:" + m[1]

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

def recovery_run(run, job_page, revision, run_id):
    repo = "IndoERP/ERPForAll"
    if not (run.get("id") == run_id and run.get("path") == ".github/workflows/ci.yml"
            and run.get("event") == "push" and run.get("head_branch") == "release/v1.0-rc"
            and run.get("head_sha") == revision and run.get("status") == "completed"
            and run.get("conclusion") == "failure"
            and all(run[key]["full_name"] == repo for key in ("repository", "head_repository"))):
        raise ValueError("Recovery requires the failed CI push run for the current release branch head.")
    jobs = job_page["jobs"]
    by_name = {j["name"]: j for j in jobs}
    if len(jobs) != job_page["total_count"] or len(by_name) != len(jobs):
        raise ValueError("Incomplete or ambiguous job list.")
    required = {"plan": {"success", "skipped"}, "web": {"success", "skipped"},
                "rust-static": {"success"}, "rust-self-hosted": {"success"}, "publish-rc": {"failure"}}
    for name, conclusions in required.items():
        job = by_name.get(name, {})
        if (job.get("run_id") != run_id or job.get("head_sha") != revision
                or job.get("status") != "completed" or job.get("conclusion") not in conclusions):
            raise ValueError(f"Unexpected source job state: {name}")
    built = by_name["rust-self-hosted"]
    passed = {step["name"] for step in built["steps"] if step["conclusion"] == "success"}
    if not {"Package tested release candidate on the dedicated runner", "Upload release candidate artifacts"} <= passed:
        raise ValueError("The accepted build and upload steps must both have passed.")
    attempt = built["run_attempt"]
    if not isinstance(attempt, int) or not 1 <= attempt <= run["run_attempt"]:
        raise ValueError("Invalid source build attempt.")
    return attempt

def recovery_draft(release, refs, root, revision, tag, phase):
    ref = f"refs/tags/{tag}"
    requested = RC_REF.fullmatch(ref)
    tags = {name: sha for sha, name in (line.split() for line in refs.splitlines())}
    if (not requested or tags.get(ref) != revision or "refs/tags/v1.0.0" in tags
            or any(int(m[1]) > int(requested[1]) for name in tags if (m := RC_REF.fullmatch(name)))):
        raise ValueError("The requested tag must be the latest RC and identify the tested revision.")
    if (release.get("tag_name") != tag or release.get("draft") is not True
            or release.get("prerelease") is not True or release.get("immutable") is True):
        raise ValueError("Only the matching unpublished prerelease draft may be recovered.")
    _, names = file_names(revision)
    names = {n for n in names if not n.endswith(".docker.tar.gz")}
    if phase == "complete":
        names.update(("RELEASE.json", "SHA256SUMS"))
    assets = release["assets"]
    if len(assets) != len(names) or {a["name"] for a in assets} != names:
        raise ValueError("Unexpected draft asset set; existing assets will not be overwritten.")
    for asset in assets:
        path = root / asset["name"]
        if (asset.get("state") != "uploaded" or asset.get("size") != path.stat().st_size
                or asset.get("digest") != "sha256:" + digest(path)):
            raise ValueError(f"Draft asset differs from the verified candidate: {path.name}")

def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest="command", required=True)
    for command in ("receipt", "verify", "next-tag"):
        a = sub.add_parser(command)
        a.add_argument("path", type=pathlib.Path)
        a.add_argument("revision")
        if command == "receipt":
            a.add_argument("output", type=pathlib.Path)
    sub.add_parser("image-id").add_argument("path", type=pathlib.Path, help="saved image, or - for standard input")
    recovery = sub.add_parser("recovery-run")
    recovery.add_argument("run", type=pathlib.Path)
    recovery.add_argument("jobs", type=pathlib.Path)
    recovery.add_argument("revision")
    recovery.add_argument("run_id", type=int)
    draft = sub.add_parser("recovery-draft")
    draft.add_argument("release", type=pathlib.Path)
    draft.add_argument("refs", type=pathlib.Path)
    draft.add_argument("root", type=pathlib.Path)
    draft.add_argument("revision")
    draft.add_argument("tag")
    draft.add_argument("phase", choices=("initial", "complete"))
    args = p.parse_args()
    if args.command != "image-id" and not SHA.fullmatch(args.revision):
        p.error("Expected a full source commit SHA.")
    try:
        if args.command == "image-id":
            with (sys.stdin.buffer if str(args.path) == "-" else args.path.open("rb")) as stream:
                print(image_config(stream))
        elif args.command == "receipt":
            args.output.write_text(json.dumps(select_receipt(args.path, args.revision), indent=2) + "\n")
        elif args.command == "verify":
            print(verify_artifacts(args.path, args.revision))
        elif args.command == "recovery-run":
            print(recovery_run(json.loads(args.run.read_text()), json.loads(args.jobs.read_text()),
                               args.revision, args.run_id))
        elif args.command == "recovery-draft":
            recovery_draft(json.loads(args.release.read_text()), args.refs.read_text(), args.root,
                           args.revision, args.tag, args.phase)
        else:
            print(next_tag(args.path.read_text(), args.revision))
    except (OSError, ValueError, TypeError, KeyError, tarfile.TarError) as exc:
        p.exit(1, f"RC gate: {exc}\n")

if __name__ == "__main__":
    main()
