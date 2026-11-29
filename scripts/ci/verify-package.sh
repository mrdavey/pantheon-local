#!/bin/sh
set -eu
cd bin
set -- pantheon-local-*.tar.gz
if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
  echo "Expected one Pantheon Local archive in bin/." >&2
  exit 1
fi
archive=$1
if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum "$archive")
else
  actual=$(shasum -a 256 "$archive")
fi
if [ "$actual" != "$(cat "$archive.sha256")" ]; then
  echo "Checksum does not match $archive." >&2
  exit 1
fi
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT HUP INT TERM
tar -xzf "$1" -C "$stage"
cd "$stage/$(basename "$1" .tar.gz)"
export SWARM_UPDATE_URL=off
./tests/e2e --ignored --exact packaged_guides_resolve_local_and_source_links
./tests/e2e
./tests/experiments
