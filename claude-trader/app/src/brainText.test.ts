import assert from "node:assert/strict";
import test from "node:test";
import { BRAIN_HELP, MODE_TEXT, doneText, fromText, openText } from "./brainText.ts";

const summary = { file: "x.ctbrain", format: 1, schema: 2, appVersion: "0.1.99", os: "macos", createdMs: 1_800_000_000_000, items: [], patternMemory: false, vaultFiles: 0, bytes: 1 };

test("brain words are plain and say what happens", () => {
  assert.match(fromText(summary), /Made on a Mac on .*app version 0\.1\.99/);
  assert.equal(openText(0), "No paper positions are open.");
  assert.match(openText(2), /2 paper positions are open\. Importing first closes them/);
  const done = doneText({ added: [{ label: "a", count: 3 }], alreadyHere: 1, settings: 4, vaultFiles: 1, vaultFolder: "D:\\v", backup: "b", notes: [] });
  assert.match(done, /3 records added, 1 already here/);
  assert.match(done, /1 note written to D:\\v/);
  for (const s of [BRAIN_HELP, MODE_TEXT.merge, MODE_TEXT.replace, fromText(summary), openText(1), done]) assert.ok(!/—|–/.test(s), s);
  assert.match(BRAIN_HELP, /never put in it/);
});
