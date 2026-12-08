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
