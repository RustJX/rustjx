import { expect, test } from "bun:test";
import { shareRead } from "../react/shared-read";

test("superseded consumers finish before the shared request settles", async () => {
  let finish!: (value: string) => void;
  const wait = shareRead(new Promise<string>(resolve => { finish = resolve; }));
  for (let i = 0; i < 50; i++) {
    const consumer = new AbortController();
    const result = wait(consumer.signal).catch(error => error);
    consumer.abort("superseded");
    expect(await result).toBe("superseded");
  }
  const latest = wait(new AbortController().signal);
  finish("page");
  expect(await latest).toBe("page");
});
