import { expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

test("overlapping publications in one Bun process produce complete, immutable assets", async () => {
  const cwd = await mkdtemp(join(tmpdir(), "rustjx-publish-"));
  const module = import.meta.resolve("../react/publish.ts");
  const script = `
    import { publishBuild } from ${JSON.stringify(module)};
    await Promise.all(["a", "b", "c"].map(release =>
      publishBuild(release + ".js", release + ".css", release)
    ));
  `;
  // A separate process lets the deadline fire even if a synchronous lock blocks Bun.
  const worker = Bun.spawn([process.execPath, "-e", script], { cwd });
  const timer = setTimeout(() => worker.kill(), 4_000);
  try {
    expect(await worker.exited).toBe(0);
    const assets = join(cwd, "dist/public/assets");
    const release = await readFile(join(cwd, "dist/assets.rs"), "utf8");
    expect(["a", "b", "c"]).toContain(release);
    for (const id of ["a", "b", "c"]) {
      for (const ext of ["js", "css"]) {
        const body = id + "." + ext;
        const hash = createHash("sha256").update(body).digest("hex");
        expect(await readFile(join(assets, `rustjx-v1-${hash}.${ext}`), "utf8")).toBe(body);
      }
    }
    expect(await readdir(join(cwd, "dist/public"))).toEqual(["assets"]);
    expect(await readdir(join(assets, ".rustjx-stage"))).not.toContain("pending");
  } finally {
    clearTimeout(timer);
    await rm(cwd, { force: true, recursive: true });
  }
});
