# Task: fix a colleague's definition

The file `app.aip` in your workspace was written by a colleague for this specification, and it is wrong in more than one place.
Fix it. Keep the structure; change only what is needed.

A signed-in member can read their own items, and on their own items only:

1. **reserve** a quantity `qty` (a whole number from 1 to 50): the stock goes down by `qty`. It is refused, changing nothing,
   when the stock is lower than `qty` (reserving exactly the remaining stock is allowed).
2. **restock** a quantity `qty` (1 to 50): the stock goes up by `qty`. It is refused, changing nothing, when the result would
   exceed the field's limit of 1000.
3. **rename** the item (change `title` only) with optimistic concurrency: the caller sends the `version` it last read, the
   change is refused with a conflict when the stored version differs, and every successful rename increases `version` by one.

Somebody else's item can never be changed. Each operation acts on one item per request.

Check your work with `node tools/author-loop/eval.mjs evaluate <your workspace>`. It runs the compiler check, then a live
service against a disposable database, and prints what failed. You may run it as often as you like. Do not read the files under
`tools/author-loop/tasks` other than your own `TASK.md`. Edit only `app.aip`.
