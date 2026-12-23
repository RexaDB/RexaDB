import type { Connection } from "../db/schema";
import {
  encryptConnectionString,
  decryptConnectionString,
} from "./connection-encryption";

const prefix = "rexadb:v1:";
const rounds = 600_000;

export function portable(c: Connection) {
  if (
    ("credentialError" in c && c.credentialError) ||
    !c.name ||
    !c.connectionString ||
    c.connectionString.startsWith("workspace:")
  )
    throw Error("Unavailable connection");
  const groups = (c as Connection & { groups?: string[] }).groups;
  const tags = typeof c.tags === "string" && c.tags ? JSON.parse(c.tags) : c.tags;
  return {
    tags: Array.isArray(tags) ? tags.filter((t): t is string => typeof t === "string") : undefined,
    groups: Array.isArray(groups) ? groups.filter(g => typeof g === "string") : undefined,
    icon: c.icon ?? undefined,
    name: c.name,
    connectionString: c.connectionString,
    connectionType: c.connectionType ?? undefined,
    host: c.host ?? undefined,
    port: c.port ?? undefined,
    database: c.database ?? undefined,
    username: c.username ?? undefined,
    password: c.password ?? undefined,
    authToken: c.authToken ?? undefined,
    sslMode: c.sslMode ?? undefined,
    color: c.color,
    group: c.group,
    isFavorite: c.isFavorite ?? undefined,
  };
}
export type Draft = ReturnType<typeof portable>;
export type Backup = {
  id: string;
  name: string;
  updated_at: string;
  encrypted_connection: string;
  iv: string;
  salt: string;
};

export async function seal(
  owner: string,
  pass: string,
  connections: Connection[],
) {
  if (!owner || pass.trim().length < 12 || !connections.length)
    throw Error("Invalid backup");
  const name = prefix + crypto.randomUUID();
  const { encrypted, iv, salt } = await encryptConnectionString(
    pass,
    JSON.stringify({ owner, name, items: connections.map(portable) }),
    rounds,
  );
  return {
    p_name: name,
    p_encrypted_connection: encrypted,
    p_iv: iv,
    p_salt: salt,
    p_sort_order: 0,
  };
}

export async function unseal(
  owner: string,
  pass: string,
  row: Backup,
): Promise<Draft[]> {
  const modern = row.name.startsWith(prefix);
  const raw = await decryptConnectionString(
    pass,
    row.encrypted_connection,
    row.iv,
    row.salt,
    modern ? rounds : 250_000,
  );
  if (!modern)
    return [portable({ name: row.name, connectionString: raw } as Connection)];
  const data = JSON.parse(raw);
  if (
    data.owner !== owner ||
    data.name !== row.name ||
    !Array.isArray(data.items)
  )
    throw Error("Invalid backup");
  return data.items.map(portable);
}
