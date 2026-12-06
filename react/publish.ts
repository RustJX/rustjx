import { Database } from "bun:sqlite";
import { createHash } from "node:crypto";
import { mkdir, rename, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";

export async function publishBuild(client: string, styles: string, snapshot: string) {
  const publicAssets = join("dist", "public", "assets");
  await mkdir(publicAssets, { recursive: true });
  for (const [body, extension] of [[client, "js"], [styles, "css"]]) {
    const digest = createHash("sha256").update(body).digest("hex");
    const destination = join(publicAssets, `rustjx-v1-${digest}.${extension}`);
    await publish(destination, body, join(publicAssets, ".rustjx-stage"));
  }
  await publish(join("dist", "assets.rs"), snapshot, join("dist", ".rustjx-stage"));
}

async function publish(destination: string, text: string, staging: string) {
  await mkdir(staging, { recursive: true });
  const lock = new Database(join(staging, "publisher.sqlite"), { create: true });
  try {
    lock.exec("PRAGMA busy_timeout = 0");
    // SQLite's filesystem lock spans processes and PID namespaces. A crash
    // releases the lock, so the next owner can overwrite the unfinished file.
    // Yield on contention so a publisher in this same event loop can finish its I/O.
    const deadline = performance.now() + 60_000;
    while (true) {
      try {
        lock.exec("BEGIN IMMEDIATE");
        break;
      } catch (error) {
        if ((error as { code?: string }).code !== "SQLITE_BUSY" || performance.now() >= deadline) throw error;
        await Bun.sleep(20);
      }
    }
    const temporary = join(staging, "pending");
    try {
      await writeFile(temporary, text);
      await rename(temporary, destination);
    } finally {
      await rm(temporary, { force: true });
    }
  } finally {
    lock.close();
  }
}
