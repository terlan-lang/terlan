// Shared Cargo targets can retain dep-info pointing at a different checkout.
// Invalidate workspace fingerprints, preserving outputs and registry caches.
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');

function workspacePackages(metadata) {
  const members = new Set(metadata.workspace_members);
  return metadata.packages.filter(pkg => members.has(pkg.id));
}

function invalidateWorkspaceCache(metadata, target, names = new Set(workspacePackages(metadata).map(pkg => pkg.name))) {
  const roots = [target];
  if (fs.existsSync(target)) {
    for (const entry of fs.readdirSync(target, { withFileTypes: true })) {
      if (entry.isDirectory()) roots.push(path.join(target, entry.name));
    }
  }
  let removed = 0;
  for (const root of roots) {
    for (const profile of ['debug', 'release']) {
      const directory = path.join(root, profile, '.fingerprint');
      if (!fs.existsSync(directory) || fs.lstatSync(directory).isSymbolicLink()) continue;
      for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
        const match = /^(.*)-[a-f0-9]{16}$/.exec(entry.name);
        if (entry.isDirectory() && match && names.has(match[1])) {
          fs.rmSync(path.join(directory, entry.name), { recursive: true });
          removed++;
        }
      }
    }
  }
  return removed;
}

// An archive can replace files in place with timestamps older than dep-info.
// Read actual inputs so this also works without a Git index or commit id.
function workspaceInputs(metadata, target, root) {
  const digests = new Map();
  function digest(relative) {
    if (digests.has(relative)) return digests.get(relative);
    const file = path.resolve(root, relative);
    if (file === target || !fs.existsSync(file)) return null;
    const hash = createHash('sha256');
    if (fs.lstatSync(file).isDirectory()) {
      for (const name of fs.readdirSync(file).sort()) {
        if (['.git', '.terlan', '_build', 'target', 'node_modules'].includes(name)) continue;
        hash.update(JSON.stringify([name, digest(path.join(relative, name))]));
      }
    } else {
      hash.update(fs.readFileSync(file));
    }
    const result = hash.digest('hex');
    digests.set(relative, result);
    return result;
  }
  const common = ['Cargo.toml', 'Cargo.lock', '.cargo', 'rust-toolchain.toml'];
  const grammar = 'docs/grammar/TERLAN_SYNTAX_SPEC.ebnf';
  // Files outside crate directories consumed by build scripts and include!s.
  const external = {
    terlan: ['crates', 'std', 'tests', 'proofs', 'docs', 'benchmarks', 'install.sh', 'install.ps1'],
    'terlan-generated-parser': [grammar],
    'terlan-grammar': [grammar],
    'terlan-grammar-validation': [grammar, 'tree-sitter-terlan/test/corpus/syntax_contract.txt'],
    'terlan-parser-generator': [grammar],
    'terlan-lexer': [
      'tree-sitter-terlan/src/sql_identifier_ranges.h',
      'compiler/self_host/src/self_host/SqlIdentifierRanges.terl',
    ],
    'terlan-test-orchestrator': ['docs/quality/RUST_VALIDATION_TIERS.tsv', 'scripts/download_validated_release_artifacts.sh'],
  };
  const packages = {};
  for (const pkg of workspacePackages(metadata)) {
    const directory = path.relative(metadata.workspace_root, path.dirname(pkg.manifest_path));
    const inputs = [...common, directory, ...(external[pkg.name] || [])];
    packages[pkg.name] = createHash('sha256')
      .update(JSON.stringify(inputs.map(input => [input, digest(input)]))).digest('hex');
  }
  return { root, packages };
}

function prepareWorkspaceCache(metadata, target, sourceRoot) {
  if (!path.isAbsolute(target) || !path.isAbsolute(sourceRoot)) {
    throw new Error('absolute Cargo target and source root required');
  }
  const marker = path.join(target, '.terlan-workspace-source-root');
  let status;
  try {
    status = fs.lstatSync(marker);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
  let previous;
  if (status) {
    if (!status.isFile() || status.isSymbolicLink()) {
      throw new Error('invalid workspace source-root marker');
    }
    try {
      previous = JSON.parse(fs.readFileSync(marker, 'utf8'));
    } catch (error) {
      if (!(error instanceof SyntaxError)) throw error;
      // Old markers contained just the root. Invalidate once on upgrade.
    }
  }
  const current = workspaceInputs(metadata, target, sourceRoot);
  const changed = new Set(Object.keys(current.packages).filter(name =>
    previous?.root !== sourceRoot || previous.packages?.[name] !== current.packages[name]));
  if (!changed.size) return { removed: 0, reused: true };
  const removed = invalidateWorkspaceCache(metadata, target, changed);
  fs.mkdirSync(target, { recursive: true });
  const temporary = `${marker}.${process.pid}.tmp`;
  fs.writeFileSync(temporary, JSON.stringify(current), { flag: 'wx' });
  fs.renameSync(temporary, marker);
  return { removed, reused: false };
}

module.exports = { invalidateWorkspaceCache, prepareWorkspaceCache };
if (require.main === module) {
  const [metadata, target, sourceRoot] = process.argv.slice(2);
  if (!metadata || !target || !sourceRoot) throw new Error('metadata, Cargo target and source root required');
  const result = prepareWorkspaceCache(
    JSON.parse(fs.readFileSync(metadata, 'utf8')),
    target,
    sourceRoot,
  );
  if (result.reused) {
    console.log(`Cargo: reuse workspace fingerprints for unchanged inputs in ${sourceRoot}`);
  } else {
    console.log(`Cargo: invalidated ${result.removed} workspace fingerprints for changed inputs`);
  }
}
