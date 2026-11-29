#!/usr/bin/env node
// Live check: does the vendored ejs solver still solve YouTube's current player?
//
// Fetches the player script YouTube serves today, from the same URL pattern the extension
// uses (read out of extension/media/youtube/page.js, so the two can't drift), and runs the
// solver in extension/media/youtube/vendor/ on it, the way page.js does. When YouTube ships a
// player the solver can't handle ("a.addOnDisposeCallback is not a function", ...) this goes
// red before a user finds out. It needs the network, so it is not part of `node --test`;
// .github/workflows/youtube-solver.yml runs it on a schedule.
//
// Usage: node scripts/check-youtube-solver.mjs [--player <8-character id>] [--url <player script>]
// Exit status: 0 solved, 1 the solver failed on the player, 2 the player couldn't be fetched.
//
// The player script is code from the network, so the check runs itself again under Node's
// permission model: it can read the solver and nothing else, write nothing, start nothing.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const pageJs = path.join(root, "extension/media/youtube/page.js");
const vendor = path.join(root, "extension/media/youtube/vendor");
const self = fileURLToPath(import.meta.url);

if (!process.permission) {
  const major = Number(process.versions.node.split(".")[0]);
  const flag = major >= 24 ? "--permission" : "--experimental-permission";
  // Newer Node versions also gate the network (the check needs it); older ones don't know the flag.
  const net = process.allowedNodeEnvironmentFlags.has("--allow-net") ? ["--allow-net"] : [];
  // YouTube sets a fresh visitor's cookies in many headers (17 KB seen on GitHub's runners);
  // fetch refuses more than 16 KB of them (UND_ERR_HEADERS_OVERFLOW) unless told otherwise.
  const headers = "--max-http-header-size=65536";
  const r = spawnSync(process.execPath, [flag, headers, ...net, `--allow-fs-read=${root}`, self, ...process.argv.slice(2)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

const arg = (name) => {
  const i = process.argv.indexOf(name);
  return i < 0 ? null : process.argv[i + 1] || null;
};
const UA = "Mozilla/5.0 (X11; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0";

async function get(url) {
  const r = await fetch(url, { headers: { "User-Agent": UA }, signal: AbortSignal.timeout(60_000) });
  if (!r.ok) throw new Error(`${url}: HTTP ${r.status}`);
  return r.text();
}

let url = arg("--url");
let playerText;
try {
  if (!url) {
    let id = arg("--player");
    if (!id) {
      id = /player\\?\/([0-9a-zA-Z_-]{8})\b/.exec(await get("https://www.youtube.com/iframe_api"))?.[1];
      if (!id) throw new Error("no player id in https://www.youtube.com/iframe_api");
    }
    // page.js builds `${location.origin}/s/player/${pid}/<variant path>`; use that path.
    const template = /`\$\{location\.origin\}(\/s\/player\/\$\{pid\}\/[^`]+)`/.exec(fs.readFileSync(pageJs, "utf8"))?.[1];
    if (!template) throw new Error("page.js no longer builds the player URL the way this check reads it; update the check");
    url = `https://www.youtube.com${template.replace("${pid}", id)}`;
  }
  playerText = await get(url);
} catch (e) {
  // `fetch failed` hides the reason in `cause` (ERR_ACCESS_DENIED: the permission model; ECONNRESET, ETIMEDOUT...: the network).
  const why = e.cause ? ` (${e.cause.code || e.cause.message || e.cause})` : "";
  console.error(`COULD NOT FETCH: ${e.message}${why} [node ${process.version}]`);
  process.exit(2);
}
console.log(`player: ${url} (${(playerText.length / 1e6).toFixed(1)} MB)`);

// The signature timestamp page.js sends the player API (the same pattern as there). Without
// it the TV client is refused ("The page needs to be reloaded") with no solver error.
const sts = /(?:signatureTimestamp|sts)\s*:\s*(\d{5,})/.exec(playerText)?.[1];
if (!sts) {
  console.error("FAIL: no signatureTimestamp in the player script; page.js can't tell the player API which player it solves with");
  process.exit(1);
}
console.log(`signatureTimestamp: ${sts}`);

const libs = ["meriyah.umd.min.js", "astring.min.js", "yt.solver.core.js"].map((f) => fs.readFileSync(path.join(vendor, f), "utf8"));
const jsc = new Function(`${libs.join("\n")}\n;return jsc;`)();

// The challenges page.js sends: one `n`, and a `sig` string per signature length.
const n = "abcdefghijklmnop";
const sigs = [103, 105].map((len) => Array.from({ length: len }, (_, i) => String.fromCharCode(i)).join(""));
const problems = [];
try {
  const res = jsc({
    type: "player",
    player: playerText,
    requests: [
      { type: "n", challenges: [n] },
      { type: "sig", challenges: sigs },
    ],
    output_preprocessed: false,
  });
  const [rn, rsig] = res.responses;
  const solved = (r, inputs) => {
    if (r?.type !== "result") return String(r?.error || "no answer").split("\n")[0];
    for (const input of inputs) {
      const out = r.data?.[input];
      if (typeof out !== "string" || !out || out === input) return `unsolved challenge (${JSON.stringify(out)?.slice(0, 40)})`;
    }
    return null;
  };
  const pn = solved(rn, [n]);
  const ps = solved(rsig, sigs);
  if (pn) problems.push(`n: ${pn}`);
  if (ps) problems.push(`sig: ${ps}`);
} catch (e) {
  problems.push(`the solver threw: ${String(e?.message ?? e).split("\n")[0]}`);
}

if (problems.length) {
  console.error(`FAIL: ${problems.join("; ")}`);
  console.error("The vendored solver (extension/media/youtube/vendor, see its SOURCES.md) can't solve this player.");
  console.error("Check yt-dlp/ejs for a fix, or for which player variant yt-dlp uses (extension/media/youtube/page.js).");
  process.exit(1);
}
console.log("PASS: n and sig solved");
