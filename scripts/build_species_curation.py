#!/usr/bin/env python3
"""Build the animal pack's species curation (ADR 0029, plan §6.7).

The published species table (`species-v1.json`, from TreeOfLife-200M) keeps
every taxon BioCLIP 2 has a text embedding for, including fossils, synonym
rows, and wild relatives that BioCLIP confuses with domestic animals. The
curation is applied when the table loads (mochi-core::animals) and leaves
the published files unchanged:

  exclude  rows removed before the softmax:
           - synonym rows whose epithet is not a plain lowercase word
             (such as "Megalonyx harlani" filed under Paramylodon);
           - rows without a common name that the Paleobiology Database lists
             as extinct (species, or a genus with no living member), in the
             same class; PBDB's extinct flag is not reliable for named,
             living species, so named rows are excluded only by hand below;
           - every trilobite, and the hand-reviewed extinct species below.
  merge    a wild relative whose probability is added to the domestic
           species BioCLIP confuses it with on public photos (COCO val2017:
           cattle named banteng, sheep named Ovis gmelini). Same genus only,
           so broader groups' sums do not change.
  names    common names replaced: missing, regional, or wrong for the
           domestic form.

  python build_species_curation.py --table species-v1.json --pbdb DIR \
      --out mochi-core/src/animals/species-curation-v1.json

DIR caches the PBDB downloads (CC BY 4.0); they are fetched when absent.
"""

from __future__ import annotations

import argparse
import csv
import json
import re
import urllib.request
from pathlib import Path

VERSION = 1
PBDB = "https://paleobiodb.org/data1.2/taxa/list.csv"
DOWNLOADS = {
    "extinct.csv": "base_name=Animalia&rank=genus,species&extant=no&taxon_status=valid&show=class",
    "extant_genera.csv": "base_name=Animalia&rank=genus&extant=yes&taxon_status=valid&show=class",
}

# Extinct and reviewed by hand: named rows PBDB flags, and fossils PBDB
# lacks that reached the top on COCO (Ursus abstrusus, Ursus vitabilis).
EXTINCT = [
    # Birds
    "Emeus crassus", "Teratornis merriami", "Circus dossenus", "Centrornis majori", "Chendytes lawi",
    "Mergus australis", "Upupa antaios", "Pinguinus impennis", "Coenocorypha chathamica", "Ciconia maltha",
    "Alectroenas nitidissimus", "Ectopistes migratorius", "Pezophaps solitaria", "Raphus cucullatus",
    "Aphanapteryx bonasia", "Diaphorapteryx hawkinsi", "Fulica chathamensis", "Gallirallus dieffenbachii",
    "Gallirallus ripleyi", "Nesoclopeus poecilopterus", "Porphyrio albus", "Porphyrio mantelli",
    "Acrocephalus luscinius", "Corvus moriorum", "Akialoa lanaiensis", "Akialoa obscura", "Akialoa stejnegeri",
    "Chloridops kona", "Ciridops anna", "Hemignathus lucidus", "Rhodacanthis palmeri", "Megalurus rufescens",
    "Moho apicalis", "Moho bishopi", "Moho braccatus", "Moho nobilis", "Myiagra freycineti",
    "Turnagra capensis", "Fregilupus varius", "Nycticorax megacephalus", "Pterodroma jugabilis",
    "Ara tricolor", "Mascarinus mascarin", "Nestor productus", "Lophopsittacus mauritianus",
    "Sceloglaux albifacies", "Tyto ostologa", "Phalacrocorax perspicillatus", "Dendrochen robusta",
    # Mammals
    "Euceratherium collinum", "Hippotragus leucophaeus", "Hippopotamus lemerlei",
    "Hexaprotodon madagascariensis", "Neomonachus tropicalis", "Arctodus floridanus", "Arctodus simus",
    "Ursus spelaeus", "Ursus abstrusus", "Ursus vitabilis", "Canis dirus", "Thylacinus cynocephalus", "Caloprymnus campestris", "Potorous platyops",
    "Prolagus sardus", "Nothrotherium shastense", "Homo floresiensis", "Homo neanderthalensis",
    "Mammuthus columbi", "Mammuthus primigenius", "Mammut americanum", "Hexolobodon phenax",
    "Isolobodon portoricensis", "Quemisia gravis", "Boromys offella", "Brotomys contractus",
    "Brotomys voratus", "Castoroides ohioensis", "Hydrodamalis gigas", "Metaxytherium floridanum",
]
EXTINCT_CLASSES = {"Trilobita"}

MERGE = {
    "Bos javanicus": "Bos taurus",    # banteng; Bali cattle are its domestic form
    "Bos sauveli": "Bos taurus",      # kouprey
    "Ovis gmelini": "Ovis aries",     # mouflon, the domestic sheep's ancestor
    "Equus ferus": "Equus caballus",  # the wild horse species includes the domestic horse
    "Cavia cobaya": "Cavia porcellus",
}

NAMES = {
    "Ovis aries": "sheep",            # the table says "Muflon"
    "Canis lupus": "dog or gray wolf",  # one row covers both; the table says "Domestic Dog"
    "Canis lycaon": "eastern wolf",
    "Alces alces": "moose",           # "Eurasian Elk" outside Europe means wapiti
    "Alces machlis": "moose",
    "Gavia immer": "common loon",     # "Great Northern Diver"
    "Gallus gallus": "chicken",       # "Red Junglefowl"
    "Equus asinus": "donkey",         # "Ass"
    "Capra hircus": "goat",           # "Domestic Goat"
    "Bos taurus": "cattle",
    "Equus caballus": "horse",
}


def fetch(directory: Path) -> None:
    directory.mkdir(parents=True, exist_ok=True)
    for name, query in DOWNLOADS.items():
        path = directory / name
        if not path.exists():
            with urllib.request.urlopen(f"{PBDB}?{query}", timeout=600) as response:
                path.write_bytes(response.read())


def build(table: Path, pbdb: Path, extinct=EXTINCT, merge=MERGE, names=NAMES) -> dict:
    taxa = json.loads(table.read_text(encoding="utf-8"))["taxa"]
    fetch(pbdb)
    extinct_species, extinct_genera = {}, {}
    for row in csv.DictReader((pbdb / "extinct.csv").open(encoding="utf-8")):
        name = row["accepted_name"] or row["taxon_name"]
        (extinct_species if row["accepted_rank"] == "species" else extinct_genera)[name] = row["class"]
    living_genera = {row["taxon_name"] for row in csv.DictReader((pbdb / "extant_genera.csv").open(encoding="utf-8"))}

    binomials = {f"{t[5]} {t[6]}" for t in taxa}
    for name in [*extinct, *merge, *merge.values(), *names]:
        if name not in binomials:
            raise ValueError(f"{name} is not in the table")
    for alias, target in merge.items():
        if alias.split()[0] != target.split()[0]:
            raise ValueError(f"{alias} -> {target} crosses genera")

    exclude, reasons = set(extinct), {"hand-reviewed": len(extinct)}
    for t in taxa:
        genus, epithet, cls, common = t[5], t[6], t[2], t[7]
        binomial = f"{genus} {epithet}"
        reason = None
        if not re.fullmatch(r"[a-z][a-z-]*", epithet):
            reason = "synonym row"
        elif cls in EXTINCT_CLASSES:
            reason = "extinct class"
        elif not common and extinct_species.get(binomial) in (cls, ""):
            reason = "PBDB extinct species"
        elif not common and genus not in living_genera and extinct_genera.get(genus) in (cls, ""):
            reason = "PBDB extinct genus"
        if reason and binomial not in exclude and binomial not in merge.values() and binomial not in names:
            exclude.add(binomial)
            reasons[reason] = reasons.get(reason, 0) + 1
    print(f"{len(taxa)} rows; excluded {len(exclude)}: {reasons}; merged {len(merge)}; renamed {len(names)}")
    return {"version": VERSION, "exclude": sorted(exclude), "merge": dict(merge), "names": dict(names)}


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--table", type=Path, required=True)
    parser.add_argument("--pbdb", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    curation = build(args.table, args.pbdb)
    args.out.write_text(json.dumps(curation, ensure_ascii=False, indent=0) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
