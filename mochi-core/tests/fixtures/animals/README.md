# Animal naming fixture

Cut from the animal pack's species table by `scripts/build_animal_pack.py --fixture`:
the 96 table rows nearest to the animal crops MegaDetector v6 finds in
scikit-image's sample photographs, those crops' BioCLIP 2 embeddings, and the
tags the Python reference gives them over these rows.

- Species names, lineages, and text embeddings: TreeOfLife-200M
  (`imageomics/TreeOfLife-200M@5f2dc493b3dc0e544438a04038ab15faa646b749`), CC0
  as a compilation; the embeddings come from BioCLIP 2 (MIT). No image from the
  dataset is included.
- Sample photographs: scikit-image `data` (see its licence notes); only
  embeddings of crops are stored here.
