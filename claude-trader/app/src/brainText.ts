/** Words for Settings > Data folder > Export and import the brain. Plain text, no long dashes. */

export interface BrainCount { label: string; count: number }

export interface BrainSummary {
  file: string;
  format: number;
  schema: number;
  appVersion: string;
  os: string;
  createdMs: number;
  items: BrainCount[];
  patternMemory: boolean;
  vaultFiles: number;
  bytes: number;
}

export interface BrainCheck { summary: BrainSummary; openPositions: number }

export interface BrainImportReport {
  added: BrainCount[];
  alreadyHere: number;
  settings: number;
  vaultFiles: number;
  vaultFolder: string;
  backup: string;
  notes: string[];
}

export type BrainMode = "merge" | "replace";

export const BRAIN_HELP = "One file with everything the bot has learned: its learning model, lane records, closed paper trades, creator reputation, followed accounts, Strategy Lab results and settings. Use it to move from a Mac to Windows or back. Keys, passwords, webhook addresses and the Chrome pairing are never put in it, so save those again on the other computer.";

export const MODE_TEXT: Record<BrainMode, string> = {
  merge: "Merge (recommended): keeps the trades on this computer and adds the ones from the file, without duplicates. Settings and learned values come from the file.",
  replace: "Replace: removes the learning history on this computer and uses the file instead. A backup of the database is saved first.",
};

const OS_NAMES: Record<string, string> = { macos: "a Mac", windows: "Windows", linux: "Linux" };

export function fromText(s: BrainSummary): string {
  const made = s.createdMs ? new Date(s.createdMs).toLocaleString() : "an unknown time";
  return `Made on ${OS_NAMES[s.os] ?? "another computer"} on ${made}${s.appVersion ? `, app version ${s.appVersion}` : ""}.`;
}

export function openText(n: number): string {
  if (n <= 0) return "No paper positions are open.";
  return `${n} paper position${n === 1 ? " is" : "s are"} open. Importing first closes ${n === 1 ? "it" : "them"} the normal way.`;
}

export function doneText(r: BrainImportReport): string {
  const added = r.added.reduce((a, c) => a + c.count, 0);
  const parts = [`Imported. ${added} record${added === 1 ? "" : "s"} added, ${r.alreadyHere} already here, ${r.settings} settings and learned values taken from the file.`];
  if (r.vaultFiles > 0) parts.push(`${r.vaultFiles} note${r.vaultFiles === 1 ? "" : "s"} written to ${r.vaultFolder}.`);
  parts.push(...r.notes);
  parts.push("Close and open the app once to see an imported dashboard layout.");
  return parts.join(" ");
}
