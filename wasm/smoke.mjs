// Loads the playground's compiler and runs one program with it, the way
// the website does: catches a playground that builds but doesn't work.
//   node wasm/smoke.mjs wasm/target/wasm32-unknown-unknown/release/binx_wasm.wasm
import { readFileSync } from "node:fs";

const bytes = readFileSync(process.argv[2]);
// The same clock functions the website's worker gives it.
const { instance } = await WebAssembly.instantiate(bytes, {
  env: { binx_now: () => performance.now(), binx_wall: () => Date.now() },
});
const w = instance.exports;

const result = (r) =>
  JSON.parse(new TextDecoder().decode(new Uint8Array(w.memory.buffer, r, w.binx_result_len())));

const call = (fn, text, ...rest) => {
  const data = new TextEncoder().encode(text);
  const p = w.binx_alloc(data.length);
  new Uint8Array(w.memory.buffer, p, data.length).set(data);
  const r = fn(p, data.length, ...rest);
  const out = result(r);
  w.binx_free(p, data.length);
  return out;
};

const src = `import math.{pi}

let CITY = "Montreal"

type Order {
  lines: List[Int]

  fn total(self) -> Int {
    var sum = 0
    for l in self.lines {
      sum += l
    }
    sum
  }

  var fn add(self, cents: Int) {
    self.lines.push(cents)
  }
}

fn main() {
  var o = Order([])
  o.add(250)
  o.add(100)
  print("{CITY}: {o.total()}")
  print(pi() == math.pi())
}
`;

const started = call(w.binx_run_start, src);
if (!started.ok) {
  console.error("refused:", JSON.stringify(started.diagnostics));
  process.exit(1);
}
let out = "";
for (let i = 0; i < 1000; i++) {
  const r = result(w.binx_run_step(100000));
  out += r.out ?? "";
  if (r.state === "done") break;
}
if (out !== "Montreal: 350\ntrue\n") {
  console.error(`expected "Montreal: 350" and "true", got ${JSON.stringify(out)}`);
  process.exit(1);
}
// Calculations: their three errors, none of them "unused" (shown greyed).
const strict = [
  ["let b = a\n    - 1\n  print(b)", /goes nowhere/],
  ["let b = a +\n    1\n  print(b)", /without parentheses/],
  ["print(a + (if a > 0 {\n    a = 2\n    a\n  } else {\n    0\n  }))", /changes `a` in the middle/],
];
for (const [code, message] of strict) {
  const [first] = call(w.binx_check, `fn main() {\n  var a = 1\n  a += 1\n  ${code}\n}\n`).diagnostics;
  if (first?.kind !== "error" || !message.test(first.message)) {
    console.error("calculation:", JSON.stringify(first));
    process.exit(1);
  }
}
// As the page does: a check as you type, then completion from it.
const checked = call(w.binx_check, src);
if (checked.diagnostics.length > 0) {
  console.error("check:", JSON.stringify(checked.diagnostics));
  process.exit(1);
}
// Code nested without end is an error, not a crash of the page.
const deep = [
  `fn main() {\n  print(${"(".repeat(5000)}1${")".repeat(5000)})\n}\n`,
  `fn main() {\n  print(1${" + 1".repeat(5000)})\n}\n`,
];
for (const code of deep) {
  const [first] = call(w.binx_check, code).diagnostics;
  if (!/more than \d+ (levels|steps)/.test(first?.message)) {
    console.error("nested code:", JSON.stringify(first));
    process.exit(1);
  }
}
const done = call(w.binx_complete, src, src.indexOf("o.add(250)") + 2);
const labels = done.items.map((i) => i.label);
if (!labels.includes("total") || !labels.includes("add") || !labels.includes("lines")) {
  console.error("a dot should offer fields and methods, got", labels);
  process.exit(1);
}
console.log("playground ok:", out.trim().replace("\n", " / "), "| after a dot:", labels.join(", "));
