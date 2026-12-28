// FINAL-02: reads the case file written by crates/aip-transport/tests/wire_value_parity.rs and prints one verdict per case,
// using the same validator the generated TypeScript client runs on operation inputs and outputs.
import { readFileSync } from "node:fs";
import { validScalar } from "../../../../crates/aip-transport/client/transport.ts";

const cases = JSON.parse(readFileSync(process.argv[2], "utf8"));
const verdicts = cases.map((c) => {
  let value;
  try {
    value = JSON.parse(c.json);
  } catch {
    return false;
  }
  return validScalar(value, c.descriptor, c.wire);
});
process.stdout.write(JSON.stringify(verdicts));
