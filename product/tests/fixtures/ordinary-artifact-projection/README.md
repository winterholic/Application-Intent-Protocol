# Scan publication projections

Independent museum digitization model. A channel points to the newest available scan across released editions according to recorded scanner ordinal, not the capture timestamp. It maintains the referenced scan, recorder identity, denormalized recorder label, edition title and capture time as one coherent summary. Edition hold and physical removal intentionally have different issue-date semantics. Sparse recorded ordinals, suppressed editions, empty summaries, rollback and ordinary-reader visibility are covered by the native service test.

No custom worker or app code is needed; this is a declarative example, not an importer or a replacement for an upstream ORM.
