import test from "node:test";
import assert from "node:assert/strict";
import { averagePerDay, barHeights, changeText, heliusLine, heliusPct, qualityText, resourceLine, stage, strictnessText } from "./curriculumText.ts";

test("the stage is named from what the model has seen", () => {
  assert.equal(stage({ active: false, strictness: 1, modelN: 0, refits: 0, startStrictness: 0.3 }).name, "Off");
  assert.equal(stage({ active: true, strictness: 0.3, modelN: 40, refits: 0, startStrictness: 0.3 }).name, "Collecting");
  assert.equal(stage({ active: true, strictness: 0.3, modelN: 400, refits: 0, startStrictness: 0.3 }).name, "Learning");
  assert.equal(stage({ active: true, strictness: 0.5, modelN: 900, refits: 6, startStrictness: 0.3 }).name, "Tightening");
  assert.equal(stage({ active: true, strictness: 1, modelN: 5000, refits: 40, startStrictness: 0.3 }).name, "Mature");
});

test("strictness and model quality are described in words, never as a bare number", () => {
  assert.equal(strictnessText(0.3), "0.30 of 1.00 (loose)");
  assert.ok(strictnessText(1).includes("as strict as shipped"));
  assert.ok(qualityText(null, 20).includes("Too early"));
  assert.ok(qualityText(0.5, 300).includes("coin flip"));
  assert.ok(qualityText(0.72, 300).includes("good"));
});

test("bars scale to the largest day and never divide by zero", () => {
  assert.deepEqual(barHeights([0, 50, 100], 0), [0, 50, 100]);
  assert.deepEqual(barHeights([0, 0], 0), [0, 0]);
  assert.equal(averagePerDay([{ learning: 0 }, { learning: 100 }, { learning: 300 }]), 200);
});

test("changes and the resource line are plain text without em dashes", () => {
  const texts = [changeText({ kind: "strictness", before: 0.3, after: 0.35 }), changeText({ kind: "switch", before: 1, after: 0 }), resourceLine({ ramMb: 142.4, dbMb: 36, eventsPerSec: 24.2 }), strictnessText(0.5), qualityText(0.6, 500)];
  for (const t of texts) assert.ok(!/\u2014/.test(t));
  assert.ok(resourceLine({ ramMb: 0, dbMb: 3, eventsPerSec: 1 }).includes("unknown"));
  assert.equal(changeText({ kind: "strictness", before: 0.3, after: 0.35 }), "Strictness tightened from 0.30 to 0.35");
});

test("the Helius line is always an estimate and shows the budget when there is one", () => {
  assert.equal(heliusLine(12_400.4, 25_000), "Helius use today: 12,400 credits (est.) of 25,000.");
  assert.equal(heliusLine(0, 0), "Helius use today: 0 credits (est.).");
  assert.equal(heliusPct(12_500, 25_000), 50);
  assert.equal(heliusPct(5, 0), 0);
  assert.match(resourceLine({ ramMb: 100, dbMb: 20, eventsPerSec: 4, heliusCredits: 1234, heliusBudget: 25_000 }), /Helius use today: 1,234 credits \(est\.\) of 25,000\.$/);
  assert.doesNotMatch(resourceLine({ ramMb: 100, dbMb: 20, eventsPerSec: 4 }), /Helius/);
});
