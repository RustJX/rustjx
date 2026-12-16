#!/bin/sh
# Smoke test for the pages-docker example.
#
# From the repository root, with Docker and curl installed:
#
#   sh examples/pages-docker/smoke-test.sh
#
# It builds the image from the example's Dockerfile, starts a container on a free
# loopback port and checks `/`, `/about` and `/live`. The container is removed
# when the script ends, also when a check fails.

set -eu

image=rustjx-pages-docker-smoke
container="rustjx-pages-docker-smoke-$$"

for tool in docker curl; do
  command -v "$tool" >/dev/null 2>&1 || {
    echo "smoke test: $tool is required but was not found" >&2
    exit 2
  }
done

[ -f examples/pages-docker/Dockerfile ] || {
  echo "smoke test: run this script from the repository root" >&2
  exit 2
}

cleanup() {
  docker rm -f "$container" >/dev/null 2>&1 || true
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

fail() {
  echo "FAIL: $*" >&2
  echo "--- container logs" >&2
  docker logs "$container" >&2 2>&1 || true
  exit 1
}

# Print the body of a route, or fail if the request does not succeed.
fetch() {
  curl -fsS --max-time 10 "http://127.0.0.1:$port$1" || fail "GET $1 did not return a successful response"
}

expect_contains() {
  body=$(fetch "$1")
  printf '%s' "$body" | grep -qF -- "$2" || fail "GET $1 does not contain '$2'"
  echo "ok   $1 contains '$2'"
}

# The same value for `RUSTJX_PUBLIC_URL` at build and run time keeps the embedded
# static HTML valid, so the image is built with the default of the Dockerfile.
docker build -f examples/pages-docker/Dockerfile -t "$image" .

docker run -d --name "$container" -p 127.0.0.1::3000 "$image" >/dev/null
port=$(docker port "$container" 3000/tcp | head -n 1 | sed 's/.*://')
[ -n "$port" ] || fail "could not find the published port of the container"

attempt=0
until curl -fsS --max-time 2 "http://127.0.0.1:$port/" >/dev/null 2>&1; do
  attempt=$((attempt + 1))
  [ "$attempt" -lt 60 ] || fail "the server did not answer on port $port within 60 seconds"
  [ "$(docker inspect -f '{{.State.Running}}' "$container")" = "true" ] || fail "the container stopped"
  sleep 1
done

expect_contains / 'RustJX without Bun'
expect_contains /about '<h1>About</h1>'
expect_contains /live '<h1>Live SSR</h1>'

# `/live` is rendered on every request, so the timestamp changes.
stamp() {
  fetch /live | grep -oE '[0-9]+ ms since epoch' | head -n 1
}
first=$(stamp)
[ -n "$first" ] || fail "GET /live has no timestamp"
sleep 1
second=$(stamp)
[ "$first" != "$second" ] || fail "GET /live returned the same timestamp twice ($first)"
echo "ok   /live timestamp changes ($first, $second)"

echo "smoke test passed"
