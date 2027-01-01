import {test} from "node:test";
import assert from "node:assert/strict";
import {controls} from "./controls.mjs";
test("public S05 messaging controls",()=>assert.deepEqual(controls(),{"checks":32,"cases":6,"observations":90}));
