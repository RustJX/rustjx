import { betterAuth, type BetterAuthOptions } from "better-auth";

declare const RustJX: { postgres(): NonNullable<BetterAuthOptions["database"]> };

export default (request: Request, env: Record<string, string>) =>
  betterAuth({
    baseURL: env.BASE_URL,
    secret: env.SECRET,
    database: RustJX.postgres(),
    socialProviders: {
      github: { clientId: env.GITHUB_CLIENT_ID, clientSecret: env.GITHUB_CLIENT_SECRET }
    },
    telemetry: { enabled: false }
  }).handler(request);
