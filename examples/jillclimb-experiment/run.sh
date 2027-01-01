#!/usr/bin/env bash
# Runs the whole experiment inside a DISPOSABLE container. It downloads third-party
# code (bazelisk, jillclimb, npm packages, Bazel's toolchains), so do not run it on a
# machine you care about. See README.md for the docker command.
set -euo pipefail

JILLCLIMB_REV=e5474ac9121e949be6c1de8c71cf2e58aa5415dc
BAZELISK_VERSION=v1.27.0
BAZELISK_ARM64_SHA256=bb608519a440d45d10304eb684a73a2b6bb7699c5b0e5434361661b25f113a5d

here=$(cd "$(dirname "$0")" && pwd)
work=${WORK_DIR:-/tmp/jillclimb-experiment}
export HOME=${HOME:-/tmp}
mkdir -p "$work"

echo "== 1. build the React server bundle and the expected HTML (Node's V8)"
rm -rf "$work/app" && mkdir "$work/app"
cp "$here"/package.json "$here"/page.jsx "$here"/build.mjs "$work/app/"
cp "$here/package-lock.json" "$work/app/"
(cd "$work/app" && npm ci --ignore-scripts --no-audit --no-fund && node build.mjs)

echo "== 2. get bazelisk $BAZELISK_VERSION"
case "$(uname -m)" in aarch64) arch=arm64 ;; x86_64) arch=amd64 ;; *) echo "unsupported arch"; exit 1 ;; esac
curl -fsSL -o "$work/bazelisk" "https://github.com/bazelbuild/bazelisk/releases/download/$BAZELISK_VERSION/bazelisk-linux-$arch"
chmod +x "$work/bazelisk"
sum=$(sha256sum "$work/bazelisk" | cut -d' ' -f1)
echo "bazelisk sha256: $sum"
if [ "$arch" = arm64 ] && [ "$sum" != "$BAZELISK_ARM64_SHA256" ]; then echo "bazelisk checksum mismatch"; exit 1; fi

echo "== 3. fetch jillclimb $JILLCLIMB_REV"
rm -rf "$work/jillclimb"
git clone --quiet https://github.com/openai/jillclimb "$work/jillclimb"
git -C "$work/jillclimb" checkout --quiet "$JILLCLIMB_REV"
mkdir "$work/jillclimb/tests/suites/react_snapshot"
cp "$here"/jillclimb-test/* "$work/app/server.js" "$work/app/cases.js" "$work/jillclimb/tests/suites/react_snapshot/"

echo "== 4. run the test"
# --norun_validations: on aarch64 Linux the CheckPanicLink validation fails with
#   "undefined symbol: getauxval" and blocks the test binary, so it is skipped here.
# The repo rule environment flags are needed because the strict repo env hides HOME from cargo.
cd "$work/jillclimb"
"$work/bazelisk" --output_user_root="$work/bazel" test \
  --norun_validations --noexperimental_strict_repo_env \
  --repo_env=HOME="$HOME" --repo_env=CARGO_HOME="$work/cargo" \
  --spawn_strategy=local --genrule_strategy=local -c opt --test_output=all \
  //tests/suites/react_snapshot:react_snapshot
