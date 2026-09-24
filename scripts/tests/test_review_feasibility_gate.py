from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from scripts.review_feasibility_gate import (
    quality_summary,
    scorecard_html,
    validate_review_cases,
)


class ReviewFeasibilityGateTests(unittest.TestCase):
    def test_scorecard_escapes_untrusted_model_text(self):
        html = scorecard_html([{
            "case": 1, "image": "001.jpg", "response": "</pre><script>alert(1)</script>"
        }])
        self.assertIn("&lt;script&gt;", html)
        self.assertNotIn("</pre><script>alert(1)</script>", html)

    def test_review_rejects_image_path_escape(self):
        with TemporaryDirectory() as directory:
            cases = [{"case": index, "image": f"{index:03d}.jpg", "response": "{}"}
                     for index in range(1, 51)]
            for case in cases:
                (Path(directory) / case["image"]).write_bytes(b"jpeg")
            validate_review_cases(cases, Path(directory))
            cases[0]["image"] = "..\\private.jpg"
            with self.assertRaisesRegex(ValueError, "invalid image name"):
                validate_review_cases(cases, Path(directory))

    def test_quality_gate_requires_all_cases_and_thresholds(self):
        scores = [{"case": case, "description": 2, "tags": 2,
                   "hallucination": False} for case in range(1, 51)]
        report = {"image_count": 50, "passed": True}
        result = quality_summary(scores, report)
        self.assertTrue(result["feasibility_passed"])
        scores[0]["hallucination"] = True
        scores[1]["hallucination"] = True
        scores[2]["hallucination"] = True
        self.assertFalse(quality_summary(scores, report)["quality_passed"])
        scores[2]["hallucination"] = False
        self.assertTrue(quality_summary(scores, report)["quality_passed"])
        scores[0]["description"] = True
        with self.assertRaisesRegex(ValueError, "invalid description"):
            quality_summary(scores, report)


if __name__ == "__main__":
    unittest.main()
