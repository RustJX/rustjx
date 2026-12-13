// The static import selects Node automatically. For dynamic dependencies use
// export const runtime = "nodejs" in the entry instead.
import { createHash } from "node:crypto";

export async function POST(request: Request) {
  const digest = createHash("sha256").update(await request.text()).digest("hex");
  return Response.json({ digest });
}
