# jillclimb experiment

An experiment for [#119](https://github.com/RustJX/rustjx/issues/119): can [OpenAI's jillclimb](https://github.com/openai/jillclimb) run a RustJX React server bundle? Nothing here is part of the default build or the Cargo workspace.

The test builds the same kind of server bundle as `react/build.ts` (one small page with a table, text that React must escape, and a module-level counter) and runs it in jillclimb. It takes a snapshot after the bundle has initialised, restores it once per render, and compares the HTML with what Node's V8 renders from a fresh context. The counter shows whether one render leaks into the next.

## Run it

`run.sh` downloads and runs third-party code (npm packages, bazelisk, jillclimb and Bazel toolchains), so run it in a disposable container, not on your machine.

```sh
docker run --rm -it --user 1000:1000 --cap-drop ALL --security-opt no-new-privileges \
  -e HOME=/tmp -e npm_config_cache=/tmp/npm-cache \
  -v "$PWD":/experiment:ro -w /tmp node:22-bookworm bash /experiment/run.sh
```

It needs network access and a few GB of disk. The first Bazel build takes a few minutes. `jillclimb-test/` is copied into a jillclimb checkout at a pinned revision.

## Tested with

| | |
| --- | --- |
| RustJX | `47b8955` (0.3.3) |
| jillclimb | `e5474ac9121e949be6c1de8c71cf2e58aa5415dc` |
| Bazel | 9.3.3, through bazelisk v1.27.0 |
| React, React DOM | 19.3.1 |
| esbuild | 0.28.2 |
| Node (expected HTML) | 22 |
| Host | Linux aarch64 |

## Findings

- The jillclimb shell and the library both ran the bundle. All three inputs produced the same HTML as V8, including the escaped `<b>`, `&`, quotes and `</h1><script>`.
- Snapshot and restore worked with both encodings from jillclimb's own snapshot examples. A restored realm starts with the counter at 1 again, so module state does not leak between renders.
- On aarch64 Linux the build fails in jillclimb's `CheckPanicLink` validation (`ld.lld: undefined symbol: getauxval`). The binaries are still produced, and the test runs with `--norun_validations`. This was not checked on x86-64.
- Bazel's strict repository environment hides `HOME` from cargo in the `rules_rs` module extension, so the build needs `--noexperimental_strict_repo_env` and `--repo_env=HOME`.
- The guest has no `TextEncoder`, `structuredClone`, `queueMicrotask`, `process` or `setTimeout`. React's legacy `renderToString` entry does not need them.

## Not covered

- The comparison is against Node's V8, not against the V8 embedded in RustJX.
- The test is a Bazel test inside the jillclimb tree. A standalone host program was not written.
- The timings the test prints come from single runs and are not a benchmark. Performance is tracked separately.
