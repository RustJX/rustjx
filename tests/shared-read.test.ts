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

test("aborting one active consumer leaves another waiting for the shared value", async () => {
  let finish!: (value: string) => void;
  const wait = shareRead(new Promise<string>(resolve => { finish = resolve; }));
  const cancelled = new AbortController();
  const continuing = new AbortController();
  const reason = new Error("visit cancelled");
  const cancelledResult = wait(cancelled.signal);
  const continuingResult = wait(continuing.signal);

  cancelled.abort(reason);
  await expect(cancelledResult).rejects.toBe(reason);
  finish("page");
  expect(await continuingResult).toBe("page");
});

test("both active consumers receive the original request error", async () => {
  let fail!: (error: Error) => void;
  const wait = shareRead(new Promise<string>((_, reject) => { fail = reject; }));
  const first = wait(new AbortController().signal);
  const second = wait(new AbortController().signal);
  const error = new Error("request failed");

  fail(error);
  for (const result of await Promise.allSettled([first, second])) {
    expect(result.status).toBe("rejected");
    if (result.status === "rejected") {
      expect(result.reason).toBe(error);
    }
  }
});
