# CLEAN-03 independent command-receipt ownership

Partial purification, not complete CLEAN-03, a product feature, hosted CI or RC.

Exact integrated parent 4b0e4d5de87826755ffabe626a9de8296c23457c (tree
4e11e408768db3d7515fa4152e22c792313146a3). The required historical
post-order lane had fourteen calls to an application-path receipt recorder.
It performs generic local command execution and records raw stdout/stderr,
exit status, expected-failure marker and a JSON receipt. The logic now has
one canonical independent owner under tools/record_command.py. Its generic
entrypoint requires an explicit artifact namespace, while the original
path is a compatibility adapter using the exact previous namespace. The
original pure test module and all project-specific ORM/native/Worker
commands remain intact. No product runtime, shell/provider discovery,
external commands or archive policy changed.

Actual verification:
- Exact original base recorder/test sources in isolated scratch: old
  existing 6/6 PASS (SHA256 764cf7ddda51a8f455104c80d8b788b691c1426aec753f7035bb78f6397d5b37).
- Candidate existing six + unchanged topic-move three + independent two
  (nine actual local command subcases and namespace controls) = 11/11 PASS
  (SHA256 32e887ebb313ed371b79d3bb83215592b98a75f546738611d6e3454e967ffa3d).
  Warning-strict existing repository discovery command focused on new
  module 2/2 PASS. A first read-only sandbox invocation could not allocate
  a temporary directory; the authorized ordinary local rerun passed.
- Separate original-code differential: exact original recorder bytes
  from parent compared to the new canonical CLI and retained adapter
  on nine synthetic local commands (success, ordinary child failure,
  marker match/mismatch, marker on success, import error, module error,
  unavailable executable, Unicode output). All 9/9 exit status,
  stdout, stderr and all three receipt file bytes exactly equal.
  Original/canonical/adapter comparison SHA256
  64e99d91f988ec4af73a80a84adfa96bc17976af4bc0f6e409edf41e58680b28.
  Independent neutral namespace actual command receipts also matched.
- Exact workflow text comparison: replacing fourteen new invocation
  path+namespace prefixes with the original path and removing only the
  added independent unit selector yields the original workflow bytes
  exactly. The historical artifact upload directory/name, command
  arguments and expected-failure behavior are unchanged. Required
  WorkflowStructureTest 11/11 PASS (SHA256
  293eda1681e8fb9f72107b88b85eb61f4e2e3e338d5c4536b6ccd3315262eb6c).
  Existing tools test discovery automatically includes the independent
  test; no additional broad gate or original selector removed.

No hosted dispatch occurred; actual hosted post-order/Worker/RC gates
remain NOT_RUN for this package. This removes an active test-tool
ownership dependency, not the old application's distinct technical
and upstream provenance requirements.
