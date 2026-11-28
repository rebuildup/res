# Review disposition

One file per third-party review finding, named `NN-<slug>.md` where `NN` is the
finding number from the review document. Each record states:

- the finding text (verbatim or faithful summary with pointer to
  `input/device-resource-utility-review-v3.md`)
- verification against primary sources (e.g., SQLite documentation)
- disposition: `accepted` / `accepted-with-modification` / `rejected`
- where the intent landed: `spec.md` section, acceptance condition ID, or ADR
- if the suggested implementation means was technically problematic: the
  evidence and the alternative adopted

Skeleton pending the review document upload.
