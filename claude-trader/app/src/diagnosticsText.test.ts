import assert from "node:assert/strict";
import test from "node:test";
import { parseDiagnostics, problems, reasonLine } from "./diagnosticsText.ts";

test("a report is read, anything else is ignored", () => {
  const d = parseDiagnostics(JSON.stringify({ ts: 1, headline: "h", status: [{ name: "Node", ok: false, text: "429" }, { name: "Mode", ok: true, text: "Paper" }], stages: [], lanes: [], topReasons: [], fills: 0 }));
  assert.ok(d);
  assert.deepEqual(problems(d).map((p) => p.name), ["Node"]);
  assert.equal(reasonLine({ code: "X", count: 1, text: "Too quiet" }), "Too quiet (1 time)");
  for (const bad of ["", "engine not ready", "DEMO: diagnostics (nothing changed)", "{}"]) assert.equal(parseDiagnostics(bad), null, bad);
});
