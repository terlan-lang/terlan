#!/usr/bin/env bash
set -euo pipefail

directory=$1
{
  for executable in terlc terlan-vm terlan-native-worker terlan-quality; do
    path="$directory/$executable"
    test -x "$path"
    test ! -L "$path"
    sha256sum "$path" | awk -v name="$executable" '{print $1, name}'
  done
} | sha256sum | awk '{print $1}'
