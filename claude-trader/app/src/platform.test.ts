import test from "node:test";
import assert from "node:assert/strict";
import { exampleFolder, isMacOS } from "./platform.ts";

test("Mac and Windows are told apart for plain example text", () => {
  assert.equal(isMacOS({ platform: "MacIntel" }), true);
  assert.equal(isMacOS({ platform: "", userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)" }), true);
  assert.equal(isMacOS({ platform: "Win32" }), false);
  assert.equal(isMacOS(undefined), false);
  assert.equal(exampleFolder(true), "/Volumes/MyDrive/ClaudeTraderData");
  assert.equal(exampleFolder(false), "D:\\ClaudeTraderData");
});
