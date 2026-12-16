// Builds latest.json, the file the in-app updater reads (Tauri v2 static JSON format):
// { version, notes, pub_date (RFC 3339), platforms: { "windows-x86_64": { signature, url }, "windows-x86_64-nsis": { same } } }
// The updater looks for "<os>-<arch>-<installer>" first and then "<os>-<arch>", so both keys are written (same as tauri-action).
// `signature` is the CONTENT of the .sig file (not a path), `version` must equal the version the installer was signed for.
// With two or more installers: --entry windows SIG ASSET --entry mac SIG ASSET --repo o/r --tag v0.1.42 (every Windows and Mac platform key is written).
// --merge existing-latest.json --version V --entry mac SIG ASSET --repo o/r --tag vV: adds the entries to an existing latest.json (everything else is kept).
// Usage: node scripts/make-latest-json.mjs --version 0.1.42 --sig-file setup.exe.sig (--url https://... | --repo o/r --tag v0.1.42 --asset name.exe) --notes-file notes.txt > latest.json
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/** Download address of a release asset. Names are percent-encoded, so a space or other odd character cannot break it. */
export function assetUrl(repo, tag, name) {
  return `https://github.com/${repo}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(name)}`;
}

export const PLATFORMS = ["windows-x86_64", "windows-x86_64-nsis"];
/** The Mac build is one universal app (aarch64 + x86_64), so every Mac key points at the same .app.tar.gz.
 *  The updater looks up "<os>-<arch>-<bundle>" first, then "<os>-<arch>"; "darwin-universal" is listed as well. */
export const MAC_PLATFORMS = ["darwin-aarch64", "darwin-aarch64-app", "darwin-x86_64", "darwin-x86_64-app", "darwin-universal"];
export const ALL_PLATFORMS = [...PLATFORMS, ...MAC_PLATFORMS];

/** latest.json for several installers. entries: [{ platforms: [keys], signature, url }]. */
export function makeLatestJsonMulti({ version, notes, pubDate, entries }) {
  if (!Array.isArray(entries) || entries.length === 0) throw new Error("no platform entries");
  const out = makeLatestJson({ version, notes, pubDate, ...entries[0], platforms: entries[0].platforms });
  for (const e of entries.slice(1)) {
    const one = makeLatestJson({ version, notes, pubDate, ...e, platforms: e.platforms });
    for (const [k, v] of Object.entries(one.platforms)) {
      if (out.platforms[k]) throw new Error(`platform ${k} is listed twice`);
      out.platforms[k] = v;
    }
  }
  return out;
}

/** Adds platform entries to an existing latest.json (the backfill of Mac files onto a Windows-only release).
 *  version, notes and pub_date stay as they are, existing platforms are kept, and the version must match. */
export function mergeLatestJson(existing, { version, entries }) {
  if (!existing || typeof existing !== "object" || !existing.platforms) throw new Error("existing latest.json has no platforms");
  if (existing.version !== version) throw new Error(`existing latest.json is version ${existing.version}, not ${version}`);
  const merged = { ...existing, platforms: { ...existing.platforms } };
  for (const e of entries) {
    const one = makeLatestJson({ version, notes: "", pubDate: existing.pub_date ?? new Date(), ...e, platforms: e.platforms });
    for (const [k, v] of Object.entries(one.platforms)) merged.platforms[k] = v;
  }
  return merged;
}

export function makeLatestJson({ version, notes, pubDate, signature, url, platforms = PLATFORMS }) {
  if (!/^\d+\.\d+\.\d+$/.test(version ?? "")) throw new Error(`bad version: ${version}`);
  if (!signature || !signature.trim()) throw new Error("signature is empty");
  if (!/^https:\/\//.test(url ?? "")) throw new Error("url must be https");
  if (/[\s"<>]/.test(url)) throw new Error("url has a space or an unsafe character (encode it)");
  if (/^(untrusted comment|[./\\]|[A-Za-z]:\\)/.test(signature.trim())) throw new Error("signature must be the content of the .sig file, not a path");
  const d = new Date(pubDate);
  if (Number.isNaN(d.getTime())) throw new Error(`bad date: ${pubDate}`);
  return {
    version,
    notes: (notes ?? "").trim(),
    pub_date: d.toISOString(),
    platforms: Object.fromEntries(platforms.map((p) => [p, { signature: signature.trim(), url }])),
  };
}

function arg(name) {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : undefined;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const read = (f) => (f ? fs.readFileSync(f, "utf8") : "");
  const common = { version: arg("version"), notes: read(arg("notes-file")), pubDate: arg("date") ?? new Date().toISOString() };
  // --entry "windows" SIGFILE ASSET  or  --entry "mac" SIGFILE ASSET  (repeatable), with --repo and --tag
  const entries = [];
  process.argv.forEach((a, i) => {
    if (a !== "--entry") return;
    const [kind, sigFile, asset] = process.argv.slice(i + 1, i + 4);
    const platforms = { windows: PLATFORMS, mac: MAC_PLATFORMS }[kind];
    if (!platforms) throw new Error(`--entry kind must be windows or mac, got ${kind}`);
    entries.push({ platforms, signature: read(sigFile), url: assetUrl(arg("repo"), arg("tag"), asset) });
  });
  const mergeFile = arg("merge");
  const json = mergeFile
    ? mergeLatestJson(JSON.parse(read(mergeFile)), { version: common.version, entries })
    : entries.length
    ? makeLatestJsonMulti({ ...common, entries })
    : makeLatestJson({ ...common, signature: read(arg("sig-file")), url: arg("url") ?? assetUrl(arg("repo"), arg("tag"), arg("asset")) });
  process.stdout.write(JSON.stringify(json, null, 2) + "\n");
}
