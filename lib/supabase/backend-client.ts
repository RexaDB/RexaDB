// SupabaseAuthAdapter only translates method names. Neon handles both services.
import { createClient, SupabaseAuthAdapter } from "@neondatabase/neon-js";

const authUrl = process.env.NEXT_PUBLIC_NEON_AUTH_URL ||
  "https://ep-bold-shape-b5yqohia.neonauth.c-7.us-east-2.aws.neon.tech/neondb/auth";
const dataUrl = process.env.NEXT_PUBLIC_NEON_DATA_API_URL ||
  "https://ep-bold-shape-b5yqohia.apirest.c-7.us-east-2.aws.neon.tech/neondb/rest/v1";

const createBackend = () => createClient({
  auth: { url: authUrl, adapter: SupabaseAuthAdapter() },
  dataApi: { url: dataUrl },
});
let cached: ReturnType<typeof createBackend> | undefined;
export async function getBackendClient(): Promise<any> {
  return cached ??= createBackend();
}

export function getEdgeFunctionUrl(slug: string): string | null {
  const functions: Record<string,string> = {
    "planetscale-oauth-callback": "planetscaleoauthcb",
    "planetscale-oauth-refresh": "planetscaleoauthref",
    "polar-sponsor-checkout": "polarsponsorcheckout",
    "create-portal-session": "createportalsession",
    "redeem-gift-code": "redeemgiftcode",
    subscribe: "subscribe",
    updates: "updates",
  };
  if (!Object.hasOwn(functions, slug)) return null;
  return `https://br-cool-bread-b5syllp3-${functions[slug]}.compute.c-7.us-east-2.aws.neon.tech/`;
}

export async function getBackendAuth(): Promise<any> {
  const client = await getBackendClient();
  return client.auth;
}

export async function invokeBackendFunction(
  slug: string,
  body?: Record<string, unknown>,
): Promise<{ data: any; error: { message: string } | null }> {
  const url = getEdgeFunctionUrl(slug);
  if (!url) return { data: null, error: { message: "No backend URL configured." } };
  try {
    const auth = await getBackendAuth();
    let token: string | null = null;
    try {
      const { data } = await auth.getSession();
      token = data?.session?.access_token ?? null;
    } catch {
      token = null;
    }
    const res = await fetch(url, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
      },
      body: JSON.stringify(body ?? {}),
    });
    const data = await res.json().catch(() => null);
    if (!res.ok) {
      return { data: null, error: { message: (data as any)?.error || `Function ${slug} failed (${res.status}).` } };
    }
    return { data, error: null };
  } catch (e) {
    return { data: null, error: { message: e instanceof Error ? e.message : String(e) } };
  }
}

export async function backendFrom(table: string): Promise<any> {
  const client = await getBackendClient();
  return client.from(table);
}

export async function backendRpc(fn: string, args?: Record<string, unknown>): Promise<any> {
  const client = await getBackendClient();
  return client.rpc(fn, args);
}
