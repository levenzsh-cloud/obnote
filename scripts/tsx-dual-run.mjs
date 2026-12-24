#!/usr/bin/env node
// Semantic comparison for the TSX transpiler dual-run:
//   node scripts/tsx-dual-run.mjs <self-out-dir> <oxc-out-dir>
// Both dirs hold <sample>.js per tests/fixtures/tsx-samples/*.tsx.
// Self output is CommonJS-ish (__h/__Fragment/__require/__exports);
// oxc output is ESM (import/export preserved, JSX classic __h).
// Each sample exports `result`; both are executed with the same
// host stubs and the awaited results deep-compared as JSON.
import { readdirSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { join, basename } from "node:path";
import { pathToFileURL } from "node:url";

const [selfDir, oxcDir] = process.argv.slice(2);
if (!selfDir || !oxcDir) {
  console.error("usage: tsx-dual-run.mjs <self-out-dir> <oxc-out-dir>");
  process.exit(2);
}

const stubModule = `
export const useState = (v) => [v, () => {}];
export const useEffect = () => {};
export const useMemo = (f) => f();
export const useRef = (v) => ({ current: v });
export const View = "View";
export const Text = "Text";
export const Checkbox = "Checkbox";
export const Card = "Card";
export default {};
`;
// ESM imports of "react"/"obnote" resolve via node_modules stubs
// placed next to the oxc outputs.
for (const name of ["react", "obnote"]) {
  const dir = join(oxcDir, "node_modules", name);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "package.json"), JSON.stringify({ type: "module", main: "index.js" }));
  writeFileSync(join(dir, "index.js"), stubModule);
}

function __h(type, props, ...children) {
  return { type: String(type), props: props ?? null, children };
}
const __Fragment = "Fragment";
function __require(spec) {
  return {
    useState: (v) => [v, () => {}],
    useEffect: () => {},
    useMemo: (f) => f(),
    useRef: (v) => ({ current: v }),
    View: "View",
    Text: "Text",
    Checkbox: "Checkbox",
    Card: "Card",
    default: {},
  };
}

for (const name of ["View", "Text", "Card", "Checkbox"]) globalThis[name] = name;

async function runSelf(file) {
  const code = readFileSync(file, "utf8");
  const __exports = {};
  const module = { exports: __exports };
  const fn = new Function("__h", "__Fragment", "__require", "__exports", "module", code);
  fn(__h, __Fragment, __require, __exports, module);
  return await __exports.result;
}

async function runOxc(file) {
  // oxc JSX classic runtime emits bare __h/__Fragment references;
  // provide them as globals before importing.
  globalThis.__h = __h;
  globalThis.__Fragment = __Fragment;
  const mod = await import(pathToFileURL(file).href);
  return await mod.result;
}

const selfFiles = readdirSync(selfDir).filter((f) => f.endsWith(".js")).sort();
let same = 0;
let diff = 0;
for (const file of selfFiles) {
  const name = basename(file, ".js");
  let selfResult, oxcResult, selfErr, oxcErr;
  try { selfResult = JSON.stringify(await runSelf(join(selfDir, file))); }
  catch (e) { selfErr = String(e && e.message || e); }
  try { oxcResult = JSON.stringify(await runOxc(join(oxcDir, file))); }
  catch (e) { oxcErr = String(e && e.message || e); }
  if (selfErr || oxcErr) {
    console.log(`EXEC-ERR ${name}: self=${selfErr ?? "ok"} oxc=${oxcErr ?? "ok"}`);
    diff++;
  } else if (selfResult === oxcResult) {
    same++;
  } else {
    console.log(`DIFF ${name}:\n  self=${selfResult}\n  oxc =${oxcResult}`);
    diff++;
  }
}
console.log(`SUMMARY same=${same} diff=${diff} total=${selfFiles.length}`);
