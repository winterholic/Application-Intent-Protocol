# Task: create a ticket

The file `app.aip` in your workspace is an AIP definition (language: see `spec/definition-syntax.md`, examples in
`product/examples/`). It lets a signed-in member read their own tickets. Do not change the existing fields or the existing read.

Extend it so that a signed-in member can create a ticket for themselves (an `owner`, a `title` and a `status`):

1. The created ticket is readable by its owner afterwards.
2. A member can never create a ticket owned by somebody else, and a refused create adds nothing.
3. An empty title or a title longer than 80 characters is refused and adds nothing.

Check your work with `node tools/author-loop/eval.mjs evaluate <your workspace>`. It runs the compiler check, then a live
service against a disposable database, and prints what failed. You may run it as often as you like. Do not read the files under
`tools/author-loop/tasks` other than your own `TASK.md`. Edit only `app.aip`.
