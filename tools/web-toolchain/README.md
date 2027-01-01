# Terlan Web Toolchain

This is the compiler-owned browser toolchain. Terlan applications do not carry
Rspack, Rsbuild, Lightning CSS or a handwritten bundler configuration.
Browser frameworks are application dependencies.

The package versions are exact and the lockfile is part of the compiler source
contract. Development checkouts provision it with:

```bash
npm ci --prefix tools/web-toolchain
```

The self-hosted distribution includes the driver and lockfile under
`share/terlan/web-toolchain` and the starter under `share/terlan/templates/web`.
Copy the driver directory to a writable location and run `npm ci` there
to provision the dependencies for your platform. The release archive
excludes `node_modules`.

## Building a typed page

Run `make test-web` after installing the locked toolchain. This target
builds the self-hosted tools and checks a page with TypeScript and CSS.
The browser tools are optional for applications without web assets.

To build the sample from the repository root with an existing compiler,
choose a fresh output directory and run

```bash
web=compiler/programs/inputs/web
bin/terlc --build --std std page.bin "$web/Page.terl"
bin/terlan-vm --emit-host page.bin render
node tools/web-toolchain/build-page.mjs --asset "$web/hello.txt" \
    ./render "$web/app.ts" "$web/site.css" public en
bin/terlc --build --std std site.bin "$web/Site.terl"
(cd public && ../bin/terlan-vm ../site.bin)
```

The renderer is a trusted local executable. It receives a content version
for both bundles as its first argument, followed by any page arguments.
Return a string rendered from a Terlan HTML template. The template owns
the HTML, including URL query encoding. Keep diagnostic output on stderr.

Each `--asset file` before the renderer copies one file into `assets/`
under its original name. Duplicate names and collisions with generated
files fail the build. The driver publishes these files together with
`assets/site.js`, `assets/site.css` and `index.html`. The last command checks
the router and files without opening a socket. Expect `main = true`.
