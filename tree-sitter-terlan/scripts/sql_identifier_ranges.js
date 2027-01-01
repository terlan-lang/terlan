// The editor consumes the compiler's Unicode data, independent of the host ICU.
const fs = require("node:fs");
const path = require("node:path");
const source = fs.readFileSync(path.join(__dirname, "../../std/core/UnicodeRanges.terl"), "utf8");
const [, data] = source.match(/^alphanumeric_table\(\): String -> "([0-O]+)"\.$/m);
if (data.length % 8) throw new Error("Incomplete alphanumeric range");

function scalar(at) {
  let value = 0;
  for (let i = at; i < at + 4; i++) value = value * 32 + data.charCodeAt(i) - 48;
  return value;
}

console.log("// Generated from std/core/UnicodeRanges.terl by scripts/sql_identifier_ranges.js.");
console.log("static const int32_t sql_identifier_ranges[][2] = {");
let previous = 127;
for (let i = 0; i < data.length; i += 8) {
  const first = scalar(i);
  const last = scalar(i + 4);
  if (first <= previous || last < first || (first <= 0xdfff && last >= 0xd800)) {
    throw new Error("Invalid alphanumeric range at " + i);
  }
  console.log(`  {0x${first.toString(16).toUpperCase()}, 0x${last.toString(16).toUpperCase()}},`);
  previous = last;
}
console.log("};");
