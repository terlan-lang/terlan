// Exercise actual Cargo reuse across two checkouts sharing a target directory.
const assert = require('node:assert/strict');
const cp = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { prepareWorkspaceCache } = require('./invalidate_workspace_cache.cjs');

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'terlan-hook-cache-'));
const target = path.join(root, 'target');
const first = path.join(root, 'first');
const second = path.join(root, 'second');
const executable = path.join(target, 'debug', `hook-cache-probe${process.platform === 'win32' ? '.exe' : ''}`);
const env = { ...process.env, CARGO_TARGET_DIR: target, CARGO_INCREMENTAL: '0', CARGO_PROFILE_DEV_DEBUG: '0' };
function cargo(cwd, args) {
  return cp.execFileSync('cargo', args, { cwd, env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
}
function output() { return cp.execFileSync(executable, [], { encoding: 'utf8' }).trim(); }

// A generated include is both a build output and a compiler input. A newer
// mtime than the consuming fingerprint forces Cargo to rebuild on exact hits.
function verifyExactRestore() {
  const probe = path.join(root, 'generated');
  fs.mkdirSync(path.join(probe, 'src'), { recursive: true });
  fs.writeFileSync(path.join(probe, 'Cargo.toml'),
    '[package]\nname="generated-probe"\nversion="0.0.0"\nedition="2021"\n[workspace]\n');
  const input = path.join(probe, 'input.txt');
  fs.writeFileSync(input, 'before');
  fs.writeFileSync(path.join(probe, 'build.rs'), `
    fn main() {
        println!("cargo:rerun-if-changed=input.txt");
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        std::fs::copy("input.txt", out.join("generated.txt")).unwrap();
    }
  `);
  fs.writeFileSync(path.join(probe, 'src/main.rs'),
    'fn main() { print!("{}", include_str!(concat!(env!("OUT_DIR"), "/generated.txt"))); }\n');
  function build(expected, fresh) {
    const artifacts = cargo(probe, ['build', '--offline', '--message-format=json'])
      .trim().split('\n').map(line => JSON.parse(line))
      .filter(message => message.reason === 'compiler-artifact' && message.executable);
    assert.equal(artifacts.length, 1);
    assert.equal(artifacts[0].fresh, fresh, 'Cargo freshness after restoring generated sources');
    assert.equal(cp.execFileSync(artifacts[0].executable, [], { encoding: 'utf8' }), expected);
  }
  build('before', false);
  cp.execFileSync('bash', [path.join(__dirname, 'refresh_compiled_cache.sh')], { cwd: root });
  build('before', true);
  fs.writeFileSync(input, 'after');
  build('after', false);
}

try {
  for (const [directory, value] of [[first, 'first'], [second, 'second']]) {
    fs.mkdirSync(path.join(directory, 'src'), { recursive: true });
    fs.writeFileSync(path.join(directory, 'Cargo.toml'), '[package]\nname="hook-cache-probe"\nversion="0.0.0"\nedition="2021"\n[workspace]\n');
    fs.writeFileSync(path.join(directory, 'src/main.rs'), `fn main() { println!("${value}"); }\n`);
  }
  const metadata = JSON.parse(cargo(first, ['metadata', '--offline', '--no-deps', '--format-version', '1']));
  assert.deepEqual(prepareWorkspaceCache(metadata, target, first), { removed: 0, reused: false });
  cargo(first, ['build', '--offline']);
  assert.equal(output(), 'first');
  cargo(second, ['build', '--offline']);
  const unprotected = output();
  const marker = path.join(target, 'debug/.fingerprint/registry-dependency-0000000000000000/retained');
  fs.mkdirSync(path.dirname(marker), { recursive: true });
  fs.writeFileSync(marker, 'keep');
  const switched = prepareWorkspaceCache(metadata, target, second);
  assert.equal(switched.reused, false);
  assert.ok(switched.removed > 0);
  assert.ok(fs.existsSync(executable), 'invalidation must preserve installed executables');
  assert.equal(fs.readFileSync(marker, 'utf8'), 'keep', 'registry fingerprints must survive');
  cargo(second, ['build', '--offline']);
  assert.equal(output(), 'second', 'validation must compile the second checkout');
  assert.deepEqual(prepareWorkspaceCache(metadata, target, second), { removed: 0, reused: true });
  const returned = prepareWorkspaceCache(metadata, target, first);
  assert.equal(returned.reused, false);
  assert.ok(returned.removed > 0);
  cargo(first, ['build', '--offline']);
  assert.equal(output(), 'first', 'returning to the original checkout must also compile its source');
  const source = path.join(first, 'src/main.rs');
  fs.writeFileSync(source, 'fn main() { println!("backdated"); }\n');
  fs.utimesSync(source, 1, 1);
  const backdated = prepareWorkspaceCache(metadata, target, first);
  assert.ok(backdated.removed > 0, 'a backdated edit in the same directory must force compilation');
  cargo(first, ['build', '--offline']);
  assert.equal(output(), 'backdated');
  fs.utimesSync(source, 2, 2);
  assert.deepEqual(prepareWorkspaceCache(metadata, target, first), { removed: 0, reused: true });
  assert.equal(fs.readFileSync(marker, 'utf8'), 'keep');
  const grammarRoot = path.join(root, 'workspace');
  const grammar = path.join(grammarRoot, 'docs/grammar/TERLAN_SYNTAX_SPEC.ebnf');
  const packages = ['terlan', 'terlan-generated-parser'].map(name => ({
    name, id: name, manifest_path: path.join(grammarRoot, 'crates', name, 'Cargo.toml'),
  }));
  const workspace = { workspace_root: grammarRoot, workspace_members: packages.map(pkg => pkg.id), packages };
  fs.mkdirSync(path.dirname(grammar), { recursive: true });
  fs.writeFileSync(grammar, 'original');
  prepareWorkspaceCache(workspace, target, grammarRoot);
  const fingerprints = packages.map(pkg =>
    path.join(target, 'aarch64-unknown-linux-gnu/release/.fingerprint', pkg.name + '-0000000000000000'));
  for (const dir of fingerprints) fs.mkdirSync(dir, { recursive: true });
  fs.mkdirSync(path.join(grammarRoot, 'crates/terlan'), { recursive: true });
  fs.writeFileSync(path.join(grammarRoot, 'crates/terlan/build.rs'), 'fn main() {}');
  assert.equal(prepareWorkspaceCache(workspace, target, grammarRoot).removed, 1);
  assert.ok(fs.existsSync(fingerprints[1]), 'compiler edits must leave the generated parser reusable');
  fs.writeFileSync(grammar, 'changed');
  assert.equal(prepareWorkspaceCache(workspace, target, grammarRoot).removed, 1);
  assert.ok(!fs.existsSync(fingerprints[1]), 'external EBNF changes must rebuild the parser');
  assert.throws(() => prepareWorkspaceCache(metadata, 'relative-target', first), /absolute Cargo target/);
  const sourceMarker = path.join(target, '.terlan-workspace-source-root');
  fs.rmSync(sourceMarker);
  fs.symlinkSync(path.join(root, 'missing'), sourceMarker);
  assert.throws(
    () => prepareWorkspaceCache(metadata, target, first),
    /invalid workspace source-root marker/,
  );
  verifyExactRestore();
  console.log(`Shared Cargo target regression passed (unprotected second checkout returned ${unprotected}).`);
} finally {
  fs.rmSync(root, { recursive: true, force: true });
}
