import {test} from "node:test";
import assert from "node:assert/strict";
import {controls} from "./controls.mjs";
test("public S09 deterministic stream controls",()=>assert.deepEqual(controls(),{"checks":34,"cases":6,"observations":56}));
