import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

from scripts.feasibility_gate import build_request, offload_evidence, validate_result, verify_artifacts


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
        self.assertIn("tags contains duplicates", errors)
        self.assertIn("tags are not lowercase", errors)
        self.assertIn("categories contain unknown IDs", errors)

    def test_validation_accepts_expected_result(self):
        result = {
            "description": "A dog sits on a grassy field.",
            "tags": ["dog", "grass", "field", "outdoor", "pet"],
            "categories": ["animals", "nature"],
        }
        self.assertEqual(validate_result(json.dumps(result)), [])

    def test_cuda_requires_real_offload_evidence(self):
        self.assertEqual(offload_evidence("offloaded 0/40 layers to GPU", "cpu")[0], True)
        self.assertEqual(offload_evidence("offloaded 40/40 layers to GPU", "cuda")[0], False)
        self.assertEqual(
            offload_evidence("ggml_cuda_init: device 0\noffloaded 40/40 layers to GPU", "cuda")[0],
            True,
        )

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


if __name__ == "__main__":
    unittest.main()
