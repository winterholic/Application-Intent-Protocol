// Run an explicitly selected public fixture; not an observed HTTP experiment.
import {execute} from "./run-public-draft.mjs";
try {
  console.log(JSON.stringify(execute(process.argv.slice(2)),null,2));
} catch(error) {
  console.error("Public draft generation failed: "+error.message);
  process.exitCode=2;
}
