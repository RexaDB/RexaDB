import { Pool } from "pg";

/** Module-scope pool (reused across requests in the isolate). */
export function makePool(max = 3): Pool {
  return new Pool({ connectionString: process.env.DATABASE_URL, max });
}

/**
 * Run a query as a specific end user: establishes identity for
 * public.auth_uid() inside SECURITY DEFINER RPCs, mirroring how Supabase
 * PostgREST sets auth.uid() from the caller JWT. Always COMMITs/ROLLBACKs.
 */
export async function callAsUser<T>(
  pool: Pool,
  userId: string,
  text: string,
  params: unknown[] = [],
): Promise<T[]> {
  const client = await pool.connect();
  try {
    await client.query("BEGIN");
    await client.query("SELECT set_config('app.current_user_id', $1, true)", [
      userId,
    ]);
    const { rows } = await client.query(text, params);
    await client.query("COMMIT");
    return rows as T[];
  } catch (e) {
    try {
      await client.query("ROLLBACK");
    } catch {
      /* ignore */
    }
    throw e;
  } finally {
    client.release();
  }
}

/** Named shape for the verified caller. */
export interface VerifiedUser {
  id: string;
  email: string | null;
  user_metadata?: Record<string, unknown>;
}

// Use the same verified identity and import checks as RLS. Never trust a
// user ID or email supplied in the request body.
const identityPool = makePool();
export async function verifyNeonUser(authHeader: string | null): Promise<VerifiedUser | null> {
  if (!authHeader?.startsWith("Bearer ")) return null;
  const base = process.env.NEON_DATA_API_URL;
  if (!base) return null;
  const response = await fetch(base.replace(/\/+$/, "") + "/rpc/auth_uid", {
    method: "POST",
    headers: { Authorization: authHeader, "Content-Type": "application/json" },
    redirect: "error",
    body: "{}",
  });
  if (!response.ok) return null;
  const id = await response.json();
  if (typeof id !== "string") return null;
  const result = await identityPool.query(
    `SELECT id, email, json_build_object('name', name, 'full_name', name) AS user_metadata
     FROM neon_auth."user" WHERE id=$1 AND "emailVerified"`, [id],
  );
  return result.rows[0] ?? null;
}
