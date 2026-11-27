from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from scripts.review_feasibility_gate import (
    quality_summary,
    scorecard_html,
    uniform_scores,
    validate_review_cases,
)


class ReviewFeasibilityGateTests(unittest.TestCase):
    def test_scorecard_escapes_untrusted_model_text(self):
        html = scorecard_html([{
            "case": 1, "image": "001.jpg", "response": "</pre><script>alert(1)</script>"
        }])
        self.assertIn("&lt;script&gt;", html)
        self.assertNotIn("</pre><script>alert(1)</script>", html)

    def test_scorecard_label_names_page_export_and_saved_state(self):
        html = scorecard_html([{"case": 1, "image": "001.jpg", "response": "{}"}],
                              "qwen3vl-2b")
        self.assertIn("Private quality review: qwen3vl-2b", html)
        self.assertIn("mochi-quality-scores-qwen3vl-2b.json", html)
        self.assertIn('"mochi-quality-qwen3vl-2b"', html)
        with self.assertRaises(ValueError):
            scorecard_html([], '"><script>')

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

    def test_uniform_owner_scores_expand_to_every_case(self):
        report = {"image_count": 50, "passed": True}
        scores = uniform_scores(report, 2, 2, False)
        self.assertEqual(len(scores), 50)
        self.assertEqual(scores[0], {
            "case": 1, "description": 2, "tags": 2, "hallucination": False
        })
        self.assertEqual(scores[-1]["case"], 50)
        summary = quality_summary(scores, report, "uniform")
        self.assertTrue(summary["feasibility_passed"])
        self.assertEqual(summary["scoring_method"], "uniform")
        self.assertEqual(quality_summary(scores, report)["scoring_method"], "per_case")
        with self.assertRaisesRegex(ValueError, "scoring method"):
            quality_summary(scores, report, "guess")
        with self.assertRaisesRegex(ValueError, r"50\+-image"):
            uniform_scores({"image_count": 49}, 2, 2, False)
        with self.assertRaisesRegex(ValueError, "0, 1, or 2"):
            uniform_scores(report, True, 2, False)


if __name__ == "__main__":
    unittest.main()
