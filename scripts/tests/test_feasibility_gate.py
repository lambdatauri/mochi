import json
import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import os
import tarfile
import unittest
import zipfile

from scripts.feasibility_gate import (
    archive_members,
    PROMPT_V2,
    PROMPT_V3,
    build_request,
    normalize_result,
    offload_evidence,
    percentile_nearest_rank,
    validate_result,
    verify_artifacts,
)


class FeasibilityGateTests(unittest.TestCase):
    def test_request_sends_jpeg_and_structured_schema(self):
        request = build_request(b"\xff\xd8\xff", "bonsai")
        self.assertEqual(request["temperature"], 0.1)
        self.assertEqual(request["max_tokens"], 256)
        self.assertEqual(request["seed"], 1234)
        self.assertEqual(request["chat_template_kwargs"], {"enable_thinking": False})
        self.assertEqual(request["response_format"]["type"], "json_object")
        self.assertEqual(request["response_format"]["schema"]["additionalProperties"], False)
        self.assertTrue(
            request["messages"][1]["content"][1]["image_url"]["url"].startswith("data:image/jpeg;base64,")
        )

    def test_validation_rejects_malformed_and_unknown_categories(self):
        self.assertEqual(validate_result("not json"), ["response is not JSON"])
        bad = {"description": "A dog.", "tags": ["Dog"] * 5, "categories": ["unknown"]}
        errors = validate_result(json.dumps(bad))
        self.assertIn("normalized tag count is outside 5..20", errors)
        self.assertIn("categories contain unknown IDs or are not a list", errors)

    def test_normalization_deduplicates_tags_before_validation(self):
        content = json.dumps({
            "description": "  A dog sits.  ",
            "tags": ["Dog", "grass", "field", "outdoor", "pet", "DOG"],
            "categories": ["animals", "nature", "animals"],
        })
        result, errors = normalize_result(content)
        self.assertEqual(errors, [])
        self.assertEqual(result["description"], "A dog sits.")
        self.assertEqual(result["tags"], ["dog", "grass", "field", "outdoor", "pet"])
        self.assertEqual(result["categories"], ["animals", "nature"])

    def test_v2_prompt_defines_categories_and_drops_redundant_other(self):
        request = build_request(b"\xff\xd8\xff", "bonsai", PROMPT_V2)
        text = request["messages"][1]["content"][0]["text"]
        self.assertIn("interiors = indoor rooms and spaces only", text)
        self.assertIn("Never combine other with another category", text)
        self.assertNotEqual(text, build_request(b"\xff\xd8\xff", "bonsai")["messages"][1]["content"][0]["text"])
        content = json.dumps({
            "description": "A city at night.",
            "tags": ["city", "night", "lights", "fog", "buildings"],
            "categories": ["architecture", "other"],
        })
        self.assertEqual(normalize_result(content, PROMPT_V2)[0]["categories"], ["architecture"])
        self.assertEqual(normalize_result(content)[0]["categories"], ["architecture", "other"])
        only_other = content.replace('"architecture", ', "")
        self.assertEqual(normalize_result(only_other, PROMPT_V2)[0]["categories"], ["other"])

    def test_v3_limits_tags_and_normalizes_underscores(self):
        request = build_request(b"\xff\xd8\xff", "bonsai", PROMPT_V3)
        self.assertEqual(request["response_format"]["schema"]["properties"]["tags"]["maxItems"], 12)
        text = request["messages"][1]["content"][0]["text"]
        self.assertIn("5 to 12", text)
        self.assertIn("the sky counts only as the main subject", text)
        tags = ["Mountain_Range", "mountain range", "night  sky", "stars", "valley"]
        content = json.dumps({"description": "Stars.", "tags": tags, "categories": ["nature"]})
        result, errors = normalize_result(content, PROMPT_V3)
        self.assertEqual(errors, ["normalized tag count is outside 5..12"])
        tags.append("peaks")
        content = json.dumps({"description": "Stars.", "tags": tags, "categories": ["nature"]})
        result, errors = normalize_result(content, PROMPT_V3)
        self.assertEqual(errors, [])
        self.assertEqual(result["tags"], ["mountain range", "night sky", "stars", "valley", "peaks"])
        many = json.dumps({"description": "Stars.", "tags": [f"t{i}" for i in range(13)],
                           "categories": ["nature"]})
        self.assertIn("normalized tag count is outside 5..12", validate_result(many, PROMPT_V3))
        self.assertEqual(validate_result(many, PROMPT_V2), [])

    def test_validation_accepts_expected_result(self):
        result = {
            "description": "A dog sits on a grassy field.",
            "tags": ["dog", "grass", "field", "outdoor", "pet"],
            "categories": ["animals", "nature"],
        }
        self.assertEqual(validate_result(json.dumps(result)), [])

    def test_cuda_requires_real_offload_evidence(self):
        self.assertEqual(
            offload_evidence(
                "offloaded 0/40 layers to GPU\nCLIP using CPU backend\nmodel loaded", "cpu"
            )[0], True,
        )
        self.assertEqual(offload_evidence("offloaded 40/40 layers to GPU", "cuda")[0], False)
        self.assertEqual(
            offload_evidence(
                "offloaded 40/40 layers to GPU\nCLIP using CUDA0 backend\nmodel loaded", "cuda"
            )[0],
            True,
        )

    def test_offload_evidence_reads_upstream_vision_backend_line(self):
        cpu_log = (
            "load_tensors: offloaded 0/29 layers to GPU\n"
            "mtmd_backends: using CPU backend\nsrv  server_run_i: model loaded"
        )
        self.assertEqual(offload_evidence(cpu_log, "cpu")[0], True)
        self.assertEqual(offload_evidence(cpu_log, "cuda")[0], False)
        cuda_log = (
            "load_tensors: offloaded 29/29 layers to GPU\n"
            "mtmd_backends: using CUDA0 backend\nsrv  server_run_i: model loaded"
        )
        self.assertEqual(offload_evidence(cuda_log, "cuda")[0], True)

    def test_artifact_mismatch_blocks_launch(self):
        with TemporaryDirectory() as directory:
            artifact = Path(directory) / "artifact"
            artifact.write_bytes(b"example")
            args = SimpleNamespace(
                server=artifact, model=artifact, mmproj=artifact,
                server_sha256="0" * 64, model_sha256="0" * 64, mmproj_sha256="0" * 64,
            )
            with self.assertRaisesRegex(ValueError, "server SHA-256 mismatch"):
                verify_artifacts(args)

    def test_runtime_archive_verifies_every_extracted_executable(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            server = root / "llama-server.exe"
            library = root / "ggml-cpu.dll"
            model = root / "model.gguf"
            mmproj = root / "mmproj.gguf"
            archive = root / "runtime.zip"
            for path, data in ((server, b"server"), (library, b"library"),
                               (model, b"model"), (mmproj, b"mmproj")):
                path.write_bytes(data)
            with zipfile.ZipFile(archive, "w") as packed:
                packed.write(server, server.name)
                packed.write(library, library.name)
            digest = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
            args = SimpleNamespace(
                server=server, model=model, mmproj=mmproj,
                server_sha256=digest(server), model_sha256=digest(model),
                mmproj_sha256=digest(mmproj), backend="cpu",
                runtime_archive=archive, runtime_archive_sha256=digest(archive),
            )
            self.assertIn("runtime_archive", verify_artifacts(args))
            library.write_bytes(b"tampered")
            with self.assertRaisesRegex(ValueError, "extracted runtime file mismatch"):
                verify_artifacts(args)

    def test_linux_tarball_verifies_files_and_links(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            staged = root / "staged" / "llama-b1"
            staged.mkdir(parents=True)
            (staged / "llama-server").write_bytes(b"server")
            (staged / "LICENSE").write_bytes(b"licence")
            (staged / "libggml.so.1.0.0").write_bytes(b"library")
            os.symlink("libggml.so.1.0.0", staged / "libggml.so.1")
            archive = root / "runtime.tar.gz"
            with tarfile.open(archive, "w:gz") as packed:
                packed.add(staged, staged.name)
            runtime = root / "runtime"
            runtime.mkdir()
            (runtime / "llama-server").write_bytes(b"server")
            (runtime / "LICENSE").write_bytes(b"licence")
            (runtime / "libggml.so.1.0.0").write_bytes(b"library")
            os.symlink("libggml.so.1.0.0", runtime / "libggml.so.1")
            model = root / "model.gguf"
            model.write_bytes(b"model")
            digest = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
            args = SimpleNamespace(
                server=runtime / "llama-server", model=model, mmproj=model,
                server_sha256=digest(runtime / "llama-server"), model_sha256=digest(model),
                mmproj_sha256=digest(model), backend="cpu",
                runtime_archive=archive, runtime_archive_sha256=digest(archive),
            )
            self.assertIn("runtime_archive", verify_artifacts(args))
            (runtime / "libggml.so.1").unlink()
            os.symlink("elsewhere.so", runtime / "libggml.so.1")
            with self.assertRaisesRegex(ValueError, "runtime link mismatch"):
                verify_artifacts(args)
            (runtime / "libggml.so.1").unlink()
            os.symlink("libggml.so.1.0.0", runtime / "libggml.so.1")
            (runtime / "libextra.so").write_bytes(b"unverified")
            with self.assertRaisesRegex(ValueError, "unverified executables"):
                verify_artifacts(args)

    def test_tarball_rejects_unsafe_members(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            payload = root / "payload"
            payload.write_bytes(b"x")
            for member_name in ("../escape", "top/nested/file", "loose-file"):
                archive = root / "runtime.tar.gz"
                with tarfile.open(archive, "w:gz") as packed:
                    packed.add(payload, member_name)
                with self.assertRaisesRegex(ValueError, "unsafe archive member"):
                    archive_members(archive, "runtime_archive")
            archive = root / "link.tar.gz"
            with tarfile.open(archive, "w:gz") as packed:
                link = tarfile.TarInfo("top/libx.so")
                link.type, link.linkname = tarfile.SYMTYPE, "/usr/lib/libx.so"
                packed.addfile(link)
            with self.assertRaisesRegex(ValueError, "unsafe archive link"):
                archive_members(archive, "runtime_archive")

    def test_p95_uses_nearest_rank(self):
        self.assertEqual(percentile_nearest_rank(list(range(1, 21)), 0.95), 19)
        self.assertIsNone(percentile_nearest_rank([], 0.95))


if __name__ == "__main__":
    unittest.main()
