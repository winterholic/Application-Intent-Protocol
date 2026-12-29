// A fresh ordinary TypeScript SDK consumer for each action. Checkpoint is a
// caller-owned file, not a server-side unread state or an opaque wire rewrite.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { connect } from "../../../../../product/sdk/index.ts";
const { AIP_BASE, AIP_TOKEN, AIP_BINDING, AIP_CHECKPOINT, AIP_ACTION, AIP_LIMIT } = process.env;
const sdk = connect(AIP_BASE, AIP_TOKEN, JSON.parse(AIP_BINDING));
const stream = "calibration_updates";
try {
  if (AIP_ACTION === "head") {
    console.log(JSON.stringify({ cursor: await sdk.events.head(stream) }));
  } else if (AIP_ACTION === "state") {
    const { rows } = await sdk.read({read:"Instrument",select:["id","revision","marker"],filter:[{field:"id",op:"eq",value:31}]});
    console.log(JSON.stringify({ rows }));
  } else if (AIP_ACTION === "page") {
    const after = existsSync(AIP_CHECKPOINT) ? readFileSync(AIP_CHECKPOINT, "utf8") : "0";
    const page = await sdk.events.read(stream, {after,limit:Number(AIP_LIMIT)});
    writeFileSync(AIP_CHECKPOINT, page.cursor);
    console.log(JSON.stringify({after,cursor:page.cursor,events:page.events}));
  } else throw new Error("unknown action");
} catch (error) {
  if (typeof error?.code !== "string") throw error;
  console.log(JSON.stringify({error:error.code}));
}
