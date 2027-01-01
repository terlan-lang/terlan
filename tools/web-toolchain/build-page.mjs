import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { constants, copyFile, mkdir, mkdtemp, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { basename, dirname, join, resolve } from 'node:path';
import { promisify } from 'node:util';
import { rspack } from '@rspack/core';
import { bundleStyles } from './css-bundle.mjs';

// The template owns HTML and URL encoding. Give it only the bundle's
// version and the caller's page arguments, never pre-escaped markup.
async function build(renderer, script, styles, destination, args, assets) {
  const parent = dirname(destination);
  await mkdir(parent, { recursive: true });
  const work = await mkdtemp(join(parent, '.' + basename(destination) + '-'));
  try {
    const sheet = join(work, 'site.css');
    await bundleStyles(styles, sheet);
    const output = join(work, 'public');
    const compiler = rspack({
      mode: 'production',
      context: dirname(script),
      entry: [sheet, script],
      devtool: false,
      // The generated stylesheet lives in a unique staging directory.
      // Assign IDs by traversal so that path never changes the script.
      optimization: { moduleIds: 'natural' },
      output: { path: join(output, 'assets'), publicPath: '/assets/',
        filename: 'site.js', cssFilename: 'site.css' },
      experiments: { css: true },
      module: { rules: [
        { test: /\.css$/, type: 'css' },
        { test: /\.ts$/, loader: 'builtin:swc-loader', options: { jsc: { parser: { syntax: 'typescript' } } } },
        { test: /\.(svg|png|woff2?)$/i, type: 'asset/resource' },
      ] },
    });
    try {
      const stats = await promisify(compiler.run.bind(compiler))();
      if (stats.hasErrors()) throw new Error(stats.toString({ all: false, errors: true }));
    } finally {
      await promisify(compiler.close.bind(compiler))();
    }
    // Static files cannot replace generated files or each other.
    for (const asset of assets) {
      await copyFile(asset, join(output, 'assets', basename(asset)), constants.COPYFILE_EXCL);
    }
    // Hash emitted bytes so checkout and staging paths cannot affect the URL.
    const version = createHash('sha256');
    for (const file of ['site.js', 'site.css']) {
      const bytes = await readFile(join(output, 'assets', file));
      if (!bytes.length) throw new Error('Empty asset ' + file);
      version.update(createHash('sha256').update(bytes).digest());
    }
    const { stdout } = await promisify(execFile)(renderer, [version.digest('hex'), ...args],
      { encoding: 'buffer', maxBuffer: 16 * 1024 * 1024 });
    if (!stdout.toString().trim()) throw new Error('Empty page');
    await writeFile(join(output, 'index.html'), stdout, { flag: 'wx' });
    await rename(output, destination);
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

const inputs = process.argv.slice(2);
const assets = [];
while (inputs[0] === '--asset') {
  inputs.shift();
  if (!inputs[0]) throw new Error('Expected a file after --asset');
  assets.push(resolve(inputs.shift()));
}
const [renderer, script, styles, destination, ...args] = inputs;
if (!destination) throw new Error('Expected [--asset file] <renderer> <entry.ts> <style.css> <output> [page arguments...]');
await build(resolve(renderer), resolve(script), resolve(styles), resolve(destination), args, assets);
