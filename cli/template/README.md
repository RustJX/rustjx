# RustJX application

From the project directory, start the server:

```sh
cargo run
```

Open [http://localhost:3000](http://localhost:3000).

For automatic rebuilds and browser reloads, run:

```sh
cargo rustjx dev
```

It watches source files in the project, rebuilds after each save and restarts the
server. Open pages reload when the new build is ready. Compilation errors stay in
the terminal and the last working server keeps serving until you fix them.

## Check TypeScript

From the generated application directory, install the local TypeScript compiler
and check your TSX changes:

```sh
npm install --save-dev typescript
cargo rustjx check
```

The check uses the application's `tsconfig.json` and reports type errors
without emitting JavaScript.

[Read the RustJX documentation](https://github.com/RustJX/rustjx#readme).
