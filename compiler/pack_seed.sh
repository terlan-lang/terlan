#!/usr/bin/env bash
# Only the VM and its portable compiler image belong in a bootstrap seed.
# Write to stdout so verification can compare an independent serialization.
set -euo pipefail
[[ $# == 1 ]]
cd "$1"
for name in RunImage compiler.bin; do
    [[ -f $name && ! -L $name && -s $name ]]
done
[[ -x RunImage && ! -x compiler.bin ]]
tar --format=ustar --mtime=@0 --owner=0 --group=0 --numeric-owner \
    --mode='u=rwX,go=rX' -cf - RunImage compiler.bin | gzip -n
