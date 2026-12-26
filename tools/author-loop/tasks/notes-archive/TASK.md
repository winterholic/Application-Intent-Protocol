# Task: archive a note

The file `app.aip` in your workspace is an AIP definition (language: see `spec/definition-syntax.md`, examples in
`product/examples/`). It lets a signed-in member read their own notes. Do not change the existing fields or the existing read.

Extend it so that:

1. A member can archive one of their own notes. Archiving sets `archived` to true. A note that is already archived cannot be
   archived again.
2. A member can never archive somebody else's note, and a refused archive changes nothing.
3. The read can be narrowed to archived or not archived notes (a filter on `archived`, equality).

Check your work with `node tools/author-loop/eval.mjs evaluate <your workspace>`. It runs the compiler check, then a live
service against a disposable database, and prints what failed. You may run it as often as you like. Do not read the files under
`tools/author-loop/tasks` other than your own `TASK.md`. Edit only `app.aip`.
