import test from "node:test";
import assert from "node:assert/strict";
import type { Connection } from "../../../lib/db/schema";
import { seal, unseal } from "../../../lib/crypto/cloud-backup";
import { encryptConnectionString } from "../../../lib/crypto/connection-encryption";

const pass = "unique backup phrase";
const c = {
  name: "private-name",
  connectionString: "postgres://private-host/db",
  password: "private-password",
  authToken: "private-token",
  tags: JSON.stringify(["test-tag"]),
  groups: ["Work","QA"],
  icon: "emoji:🚀",
  credentialRef: "keychain:local",
} as unknown as Connection;

test("backup protects metadata and separate credentials and binds the owner", async () => {
  const payload = await seal("alice", pass, [c]);
  for (const value of [...Object.values(c), pass])
    assert.ok(!JSON.stringify(payload).includes(String(value)));
  const row = {
    id: "id",
    updated_at: "",
    name: payload.p_name,
    encrypted_connection: payload.p_encrypted_connection,
    salt: payload.p_salt,
    iv: payload.p_iv,
  };
  const [restored] = await unseal("alice", pass, row);
  assert.deepEqual(restored.tags, ["test-tag"]);
  assert.deepEqual(restored.groups, ["Work","QA"]);
  assert.equal(restored.icon, c.icon);
  assert.equal(restored.password, c.password);
  assert.equal(restored.authToken, c.authToken);
  assert.equal(restored.name, c.name);
  assert.equal(restored.connectionString, c.connectionString);
  assert.ok(!("credentialRef" in restored));
  await assert.rejects(unseal("bob", pass, row));
  await assert.rejects(unseal("alice", "wrong", row));
  await assert.rejects(unseal("alice", pass, { ...row, name: row.name + "x" }));
});

test("rejects locked credentials and short passphrases", async () => {
  await assert.rejects(
    seal("alice", pass, [Object.assign({}, c, { credentialError: true })]),
  );
  await assert.rejects(seal("alice", "short", [c]));
});

test("old URL-only backups remain readable", async () => {
  const { encrypted, iv, salt } = await encryptConnectionString(
    "old",
    c.connectionString,
  );
  const [draft] = await unseal("alice", "old", {
    id: "id",
    updated_at: "",
    name: c.name,
    encrypted_connection: encrypted,
    iv,
    salt,
  });
  assert.equal(draft.connectionString, c.connectionString);
});
