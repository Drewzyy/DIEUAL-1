import { test } from "node:test";
import assert from "node:assert/strict";
import { parseTakeover } from "./uiPrefs.ts";

test("crypto takes over by default and only an explicit off turns it off", () => {
  assert.equal(parseTakeover(null), true);
  assert.equal(parseTakeover(undefined), true);
  assert.equal(parseTakeover("on"), true);
  assert.equal(parseTakeover("junk"), true);
  assert.equal(parseTakeover("off"), false);
});
