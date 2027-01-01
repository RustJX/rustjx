# RustJX examples

| Example | What it shows |
| --- | --- |
| [better-auth](better-auth/) | A TypeScript handler that connects Better Auth to RustJX's PostgreSQL adapter and configures GitHub sign-in. This is a handler snippet, not a standalone app. |
| [hybrid](hybrid/) | Two TypeScript handler snippets: a native GET endpoint and a Node POST endpoint. The Node endpoint's `node:crypto` import selects the Node runtime. |
| [pages-docker](pages-docker/) | A minimal app that builds without Bun. It serves static home and about pages, plus a `/live` route with a timestamp from a request-time Rust loader. The example README covers local and Docker builds. |
| [jillclimb-experiment](jillclimb-experiment/) | An experiment, not an app. Runs a React server bundle in OpenAI's jillclimb, restores it from a snapshot per render and compares the HTML with V8. It is separate from the default build. |
