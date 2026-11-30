import csv
import json
import tempfile
import unittest
from pathlib import Path

from scripts.build_species_curation import build

FIELDS = ["accepted_name", "taxon_name", "accepted_rank", "class"]


def row(genus, epithet, cls="Mammalia", common=""):
    return ["Animalia", "Chordata", cls, "Order", "Family", genus, epithet, common]


class BuildSpeciesCurationTests(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        self.table = self.dir / "species.json"
        self.table.write_text(json.dumps({"taxa": [
            row("Bos", "taurus", common="Cattle"),
            row("Bos", "javanicus", common="Banteng"),
            row("Ursus", "spelaeus", common="Cave bear"),
            row("Ursus", "vitabilis"),                       # extinct species, unnamed
            row("Megalonyx", "jeffersonii"),                 # extinct genus, unnamed
            row("Alces", "americanus", common="Moose"),      # PBDB wrongly extinct, named
            row("Paramylodon", "Megalonyx harlani", common="Harlan's ground sloth"),
            row("Hahnia", "nava", cls="Arachnida"),          # extinct genus of another class
            row("Elrathia", "kingi", cls="Trilobita", common="Trilobite"),
        ]}))
        pbdb = self.dir / "pbdb"
        pbdb.mkdir()
        with (pbdb / "extinct.csv").open("w", newline="") as f:
            w = csv.writer(f)
            w.writerow(FIELDS)
            w.writerow(["Ursus vitabilis", "", "species", "Mammalia"])
            w.writerow(["Alces americanus", "", "species", "Mammalia"])
            w.writerow(["Megalonyx", "", "genus", "Mammalia"])
            w.writerow(["Hahnia", "", "genus", "Insecta"])
        with (pbdb / "extant_genera.csv").open("w", newline="") as f:
            w = csv.writer(f)
            w.writerow(["taxon_name"])
            w.writerow(["Ursus"])
        self.pbdb = pbdb

    def curation(self, **lists):
        defaults = {"extinct": ["Ursus spelaeus"], "merge": {"Bos javanicus": "Bos taurus"},
                    "names": {"Bos taurus": "cattle"}}
        return build(self.table, self.pbdb, **{**defaults, **lists})

    def test_excludes_unnamed_fossils_synonyms_trilobites_and_reviewed_species(self):
        excluded = set(self.curation()["exclude"])
        self.assertEqual(excluded, {"Ursus spelaeus", "Ursus vitabilis", "Megalonyx jeffersonii",
                                    "Paramylodon Megalonyx harlani", "Elrathia kingi"})

    def test_keeps_named_species_pbdb_marks_extinct(self):
        self.assertNotIn("Alces americanus", self.curation()["exclude"])

    def test_keeps_merges_and_names(self):
        curation = self.curation()
        self.assertEqual(curation["version"], 1)
        self.assertEqual(curation["merge"], {"Bos javanicus": "Bos taurus"})
        self.assertEqual(curation["names"], {"Bos taurus": "cattle"})

    def test_rejects_unknown_names_and_cross_genus_merges(self):
        with self.assertRaisesRegex(ValueError, "not in the table"):
            self.curation(names={"Canis lupus": "dog"})
        with self.assertRaisesRegex(ValueError, "crosses genera"):
            self.curation(merge={"Bos javanicus": "Ursus spelaeus"})


if __name__ == "__main__":
    unittest.main()
