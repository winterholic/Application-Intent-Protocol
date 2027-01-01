import {test} from "node:test";
import assert from "node:assert/strict";
import {controls} from "./controls.mjs";
test("public S03 roster controls",()=>assert.deepEqual(controls(),{"checks":24,"cases":6,"observations":100}));
