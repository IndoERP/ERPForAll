#!/usr/bin/env python3
"""Standard-library tests; no network, Docker or Rust build required."""
import hashlib
import importlib.util
import io
import json
import pathlib
import tarfile
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("rc_gate", pathlib.Path(__file__).with_name("rc-release-gate.py"))
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)
REV = "a" * 40

def receipt():
    return {
        "revision": REV, "level": "normal", "verdict": "passed", "clean_tree": True,
        "scope": {"kind": "packages", "packages": sorted(gate.PACKAGES)},
    }

class GateTests(unittest.TestCase):
    def test_normal_only_and_exact_scope(self):
        self.assertTrue(gate.normal_receipt(receipt(), REV))
        for key, value in (("level", "advanced"), ("level", "basic"), ("revision", "b" * 40),
                           ("verdict", "failed"), ("clean_tree", False)):
            r = receipt()
            r[key] = value
            self.assertFalse(gate.normal_receipt(r, REV))
        for scope in ({"kind": "workspace"}, {"kind": "full"},
                      {"kind": "packages", "packages": ["erp-cli"]},
                      {"kind": "packages", "packages": sorted(gate.PACKAGES) + ["unrelated"]}):
            r = receipt()
            r["scope"] = scope
            self.assertFalse(gate.normal_receipt(r, REV))

    def test_selects_only_passing_normal_receipt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            r = receipt()
            r["level"] = "advanced"
            (root / "receipt.json").write_text(json.dumps(r))
            with self.assertRaises(ValueError):
                gate.select_receipt(root, REV)
            (root / "receipt.json").write_text(json.dumps(receipt()))
            self.assertEqual(gate.select_receipt(root, REV)["level"], "normal")

    def test_next_tag_is_monotonic_and_refuses_republication(self):
        self.assertEqual(gate.next_tag("", REV), "v1.0.0-rc.1")
        old = "b" * 40 + "\trefs/tags/v1.0.0-rc.9\n"
        self.assertEqual(gate.next_tag(old, REV), "v1.0.0-rc.10")
        with self.assertRaises(ValueError):
            gate.next_tag(REV + "\trefs/tags/v1.0.0-rc.1\n", REV)
        with self.assertRaises(ValueError):
            gate.next_tag(old + "c" * 40 + "\trefs/tags/v1.0.0\n", REV)

    def test_exact_artifact_set_and_checksums(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            version, files = gate.file_names(REV)
            build = {
                "source_revision": REV, "distribution_version": version,
                "status": "release-candidate-not-stable", "platform": "linux/amd64",
                "docker_image": f"ghcr.io/indoerp/erpforall:{version}",
                "docker_image_id": "sha256:" + "c" * 64,
                "rust_profile": "release", "runtime_smoke": "passed-no-database",
            }
            for name in files:
                (root / name).write_bytes(b"test")
            (root / "BUILD.json").write_text(json.dumps(build))
            (root / "validation-receipt.json").write_text(json.dumps(receipt()))
            (root / "SHA256SUMS").write_text("".join(
                f"{hashlib.sha256((root / name).read_bytes()).hexdigest()}  {name}\n"
                for name in sorted(files)
            ))
            self.assertEqual(gate.verify_artifacts(root, REV), build["docker_image_id"])
            (root / "BUILD.json").write_text("{}")
            with self.assertRaises(ValueError):
                gate.verify_artifacts(root, REV)

    def test_recovery_requires_the_exact_trusted_run_and_successful_build(self):
        repo = {"full_name": "IndoERP/ERPForAll"}
        run = dict(id=17, path=".github/workflows/ci.yml", event="push", head_branch="release/v1.0-rc",
                   head_sha=REV, status="completed", conclusion="failure", repository=repo,
                   head_repository=repo, run_attempt=1)
        names = ["plan", "web", "rust-static", "rust-self-hosted", "publish-rc"]
        rows = [dict(name=n, conclusion="failure" if n == "publish-rc" else "success",
                     head_sha=REV, run_id=17, run_attempt=1, status="completed") for n in names]
        rows[3]["steps"] = [dict(name=s, conclusion="success") for s in (
            "Package tested release candidate on the dedicated runner", "Upload release candidate artifacts")]
        jobs = {"total_count": len(rows), "jobs": rows}
        self.assertEqual(gate.recovery_run(run, jobs, REV, 17), 1)
        for change in ({"event": "pull_request"}, {"head_sha": "d" * 40}, {"head_branch": "main"},
                       {"path": ".github/workflows/other.yml"}, {"head_repository": {"full_name": "other/project"}}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                gate.recovery_run(run | change, jobs, REV, 17)
        for index, change in ((2, {"conclusion": "failure"}), (3, {"steps": []}),
                              (3, {"run_id": 18}), (4, {"conclusion": "success"})):
            changed = rows.copy()
            changed[index] = rows[index] | change
            with self.assertRaises(ValueError):
                gate.recovery_run(run, jobs | {"jobs": changed}, REV, 17)

    def test_recovery_authenticates_the_draft_assets_and_version(self):
        tag = "v1.0.0-rc.2"
        refs = f"{REV} refs/tags/{tag}\n"
        _, names = gate.file_names(REV)
        files = {n for n in names if not n.endswith(".docker.tar.gz")}
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            def assets(names):
                result = []
                for name in sorted(names):
                    path = root / name
                    path.write_bytes(name.encode())
                    result.append(dict(name=name, size=path.stat().st_size, digest="sha256:" + gate.digest(path),
                                       state="uploaded"))
                return result
            draft = dict(tag_name=tag, draft=True, prerelease=True, assets=assets(files))
            gate.recovery_draft(draft, refs, root, REV, tag, "initial")
            wrong = draft["assets"][0] | {"digest": "sha256:" + "0" * 64}
            for release in (draft | {"draft": False}, draft | {"immutable": True}, draft | {"tag_name": "other"},
                            draft | {"assets": [wrong, *draft["assets"][1:]]}, draft | {"assets": []}):
                with self.assertRaises(ValueError):
                    gate.recovery_draft(release, refs, root, REV, tag, "initial")
            for tags in (refs + f"{REV} refs/tags/v1.0.0\n", refs + f"{REV} refs/tags/v1.0.0-rc.3\n",
                         refs.replace(REV, "d" * 40)):
                with self.assertRaises(ValueError):
                    gate.recovery_draft(draft, tags, root, REV, tag, "initial")
            with self.assertRaises(ValueError):
                gate.recovery_draft(draft, refs, root, REV, tag, "complete")
            complete = draft | {"assets": assets(files | {"RELEASE.json", "SHA256SUMS"})}
            gate.recovery_draft(complete, refs, root, REV, tag, "complete")
            with self.assertRaises(ValueError):
                gate.recovery_draft(complete, refs, root, REV, tag, "initial")

    def test_image_id_is_the_config_digest_of_a_saved_image(self):
        def saved(manifest):
            data = json.dumps(manifest).encode()
            out = io.BytesIO()
            with tarfile.open(fileobj=out, mode="w:gz") as archive:
                for name in ("blobs/sha256/" + "d" * 64, "manifest.json", "index.json"):
                    info = tarfile.TarInfo(name)
                    info.size = len(data)
                    archive.addfile(info, io.BytesIO(data))
            return io.BytesIO(out.getvalue())
        config = "blobs/sha256/" + "c" * 64
        self.assertEqual(gate.image_config(saved([{"Config": config}])), "sha256:" + "c" * 64)
        for manifest in ([], [{"Config": config}, {"Config": config}], [{"Config": "c" * 64}], {}):
            with self.assertRaises(ValueError):
                gate.image_config(saved(manifest))

if __name__ == "__main__":
    unittest.main()
