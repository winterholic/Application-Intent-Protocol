import {test} from "node:test";
import assert from "node:assert/strict";
import {controls} from "./controls.mjs";
test("public S10 seed stock exchange controls",()=>assert.deepEqual(controls(),{"checks":33,"cases":6,"observations":66}));
