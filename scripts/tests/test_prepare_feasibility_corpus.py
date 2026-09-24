from pathlib import Path
import unittest

from scripts.prepare_feasibility_corpus import orientation_filter, select_evenly


class PrepareFeasibilityCorpusTests(unittest.TestCase):
    def test_even_selection_spans_source_without_duplicates(self):
        paths = [Path(f"{index:03d}.arw") for index in range(70)]
        selected = select_evenly(paths, 25)
        self.assertEqual(len(selected), 25)
        self.assertEqual(len(set(selected)), 25)
        self.assertLess(int(selected[0].stem), 3)
        self.assertGreater(int(selected[-1].stem), 66)

    def test_rejects_undersized_source(self):
        with self.assertRaisesRegex(ValueError, "need at least 25"):
            select_evenly([Path("only-one.arw")], 25)

    def test_orientation_applies_before_resize(self):
        self.assertTrue(orientation_filter(6).startswith("transpose=clock,scale="))
        self.assertTrue(orientation_filter(8).startswith("transpose=cclock,scale="))
        self.assertTrue(orientation_filter(1).startswith("scale="))
        with self.assertRaisesRegex(ValueError, "unsupported EXIF orientation"):
            orientation_filter(9)


if __name__ == "__main__":
    unittest.main()
