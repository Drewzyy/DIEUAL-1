import test from "node:test";
import assert from "node:assert/strict";
import { MAC_INSTALL_NOTE, MAC_INSTALL_STEPS, RELEASES_URL } from "./macInstall.ts";

test("the Mac steps are plain, complete and have no em dashes", () => {
  const all = [...MAC_INSTALL_STEPS, MAC_INSTALL_NOTE].join("\n");
  assert.ok(!all.includes("—"));
  assert.match(all, /\.dmg/);
  assert.match(all, /Applications/);
  assert.match(all, /right-click/i);
  assert.match(all, /Open Anyway/);
  assert.match(RELEASES_URL, /^https:\/\/github\.com\/Drewzyy\/DIEUAL-1\/releases\/latest$/);
});
