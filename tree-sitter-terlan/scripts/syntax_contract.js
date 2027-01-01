// Read the editor corpus once. Emit one discoverable Terlan test per example.
// The handwritten frontend owns parsing, diagnostics and tree comparisons.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const read = file => fs.readFileSync(path.join(__dirname, "..", file), "utf8");
const manifest = JSON.parse(read("../docs/grammar/fixtures/contract/syntax_conformance.json"));
const grammar = read("../docs/grammar/TERLAN_SYNTAX_SPEC.ebnf");
const parts = read("test/corpus/syntax_contract.txt").split("==================\n");
const examples = new Map();
assert.equal(parts.shift().trim(), "");
assert.equal(parts.length % 2, 0);
for (let i = 0; i < parts.length; i += 2) {
  const id = parts[i].trim();
  assert.match(id, /^[a-z][a-z0-9-]*$/);
  const fields = parts[i + 1].split("\n---\n");
  assert.equal(fields.length, 2, id);
  assert.match(fields[1].trim(), /^\(source_file\b/, id);
  assert(!examples.has(id), id);
  examples.set(id, fields.map(text => text.trim()));
}

const quote = value => JSON.stringify(value).replaceAll("${", "\\${");
const present = value => typeof value === "string" && value.trim().length > 0;
assert.deepEqual(Object.keys(manifest).sort(), ["cases", "schema"]);
assert.equal(manifest.schema, 2);
assert(Array.isArray(manifest.cases) && manifest.cases.length > 0);
console.log("import contract.Shape.\nimport frontend.diagnostics.DiagnosticCode.");
console.log("import std.core.Option.{None, Some}.\nmodule contract.CorpusTest.");
for (const item of manifest.cases) {
  const {id, rule, ebnf, compiler, editor, contextual, divergence, shape, diagnostic, ...unknown} = item;
  assert.deepEqual(Object.keys(unknown), [], id);
  for (const value of [contextual, divergence, shape, diagnostic]) {
    assert(value === undefined || present(value), id);
  }
  assert(examples.has(id), id);
  const [source, tree] = examples.get(id);
  examples.delete(id);
  assert(source && tree, id);
  assert.match(rule, /^[A-Za-z0-9_]+$/);
  assert.match(grammar, new RegExp("^" + rule + "\\s*::=", "m"), id);
  assert(["accept", "reject"].includes(ebnf) && ["accept", "reject"].includes(compiler), id);
  assert.equal(editor, /\((ERROR|MISSING)/.test(tree) ? "recover" : "accept", id);
  assert.equal(ebnf !== compiler, present(contextual), id);
  assert.equal(compiler === "accept" !== (editor === "accept"), present(divergence), id);
  assert.equal(compiler === "accept", present(shape), id);
  if (diagnostic !== undefined) {
    assert.equal(compiler, "reject", id);
    assert.match(diagnostic, /^[A-Z][A-Z_0-9]*$/);
  }
  const code = diagnostic ? `Some(DiagnosticCode.${diagnostic})` : "None";
  const check = compiler === "accept"
    ? `accepts(${quote(source)}, ${quote(shape)})`
    : `rejects(${quote(source)}, ${code})`;
  console.log(`@test pub corpus_${id.replaceAll("-", "_")}(): Bool -> Shape.${check}.`);
}
assert.deepEqual([...examples.keys()], []);
