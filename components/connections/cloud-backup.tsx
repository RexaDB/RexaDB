import { useEffect, useState, useRef } from "react";
import {
  ArrowLeft,
  ShieldCheck,
  CloudUpload,
  CloudDownload,
  LockKeyhole,
  Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { getBackendClient } from "@/lib/supabase/backend-client";
import type { Connection } from "@/lib/db/schema";
import {
  seal,
  unseal,
  type Draft,
  type Backup,
} from "@/lib/crypto/cloud-backup";

type Props = {
  owner?: string;
  email?: string;
  connections: Connection[];
  unlock: (c: Connection) => Promise<Connection>;
  restore: (c: Draft) => Promise<boolean>;
  reload: () => Promise<void>;
  back: () => void;
};

export function CloudBackup({
  owner,
  email,
  connections,
  unlock,
  restore,
  reload,
  back,
}: Props) {
  const [rows, setRows] = useState<Backup[]>([]);
  const [mode, setMode] = useState<"save" | "restore">("save");
  const [selected, setSelected] = useState<number[]>([]);
  const [preview, setPreview] = useState<Draft[]>([]);
  const [id, setId] = useState("");
  const [pass, setPass] = useState("");
  const [confirm, setConfirm] = useState("");
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [deleting, setDeleting] = useState(false);
  const active = useRef(false);
  const saving = mode === "save";
  // Indices are valid only while the local list stays in the same order.
  const order = connections.map((c) => c.id).join(",");
  useEffect(() => {
    if (saving) setSelected([]);
  }, [order, saving]);
  const items = saving ? connections : preview;
  const available = items
    .map((c, i) =>
      saving || !connections.some((local) => local.name === c.name) ? i : -1,
    )
    .filter((i) => i >= 0);
  const row = rows.find((r) => r.id === id);
  function reset() {
    setSelected([]);
    setPreview([]);
    setPass("");
    setConfirm("");
    setError("");
    setNotice("");
    setDeleting(false);
  }
  async function run(
    label: string,
    failure: string,
    action: () => Promise<void>,
  ) {
    if (!owner || busy) return;
    setBusy(label);
    setError("");
    setNotice("");
    try {
      await action();
    } catch {
      setError(failure);
    } finally {
      setBusy("");
    }
  }
  async function client() {
    const db = await getBackendClient();
    const { data } = await db.auth.getSession();
    if (!active.current || !owner || data.session?.user.id !== owner)
      throw Error();
    return db;
  }
  async function list() {
    const { data, error } = await (await client())
      .from("cloud_connections")
      .select("id,name,updated_at,encrypted_connection,iv,salt")
      .eq("user_id", owner)
      .order("updated_at", { ascending: false });
    if (error) throw error;
    setRows(data);
    setId(data[0]?.id ?? "");
  }
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, [owner]);
  function change(next: typeof mode) {
    reset();
    setMode(next);
    if (next === "restore")
      void run(
        "Loading backups…",
        "Could not load backups. Check your sign-in and retry.",
        list,
      );
  }
  function submit() {
    if (!owner) return;
    if (saving)
      void run(
        "Encrypting and saving…",
        "Could not save. Check your local credentials and cloud session.",
        async () => {
          const local: Connection[] = [];
          for (const i of selected) local.push(await unlock(connections[i]));
          const payload = await seal(owner, pass, local);
          // Only the newer RPC overload defaults p_id. Avoid ambiguous calls
          // on databases that have both migrations installed.
          let { error } = await (
            await client()
          ).rpc("save_cloud_connection", payload);
          if (error?.code === "PGRST202") {
            ({ error } = await (
              await client()
            ).rpc("save_cloud_connection", {
              ...payload,
              p_id: null,
            }));
          }
          if (error) throw error;
          reset();
          setNotice("Encrypted backup saved. Open Restore to view it.");
        },
      );
    else if (row && !preview.length)
      void run(
        "Unlocking…",
        "Could not unlock this backup. Check the passphrase or choose another backup.",
        async () => {
          await client();
          const drafts = await unseal(owner, pass, row);
          setPreview(drafts);
          setPass("");
        },
      );
    else
      void run(
        "Restoring…",
        "Restore interrupted. Check the connections on this device before retrying.",
        async () => {
          const names = new Set(connections.map((c) => c.name));
          let count = 0;
          try {
            for (const i of selected) {
              const c = preview[i];
              if (names.has(c.name)) continue;
              await client();
              if (!(await restore(c))) throw Error();
              names.add(c.name);
              count++;
            }
          } finally {
            if (count) await reload();
          }
          reset();
          setNotice("Restored " + count + " to this device.");
        },
      );
  }
  const ready = saving
    ? selected.length && pass.trim().length >= 12 && pass === confirm
    : preview.length
      ? selected.length
      : row && pass;
  return (
    <div className="h-full w-full overflow-y-auto">
      <div className="mx-auto max-w-xl space-y-5 p-6 text-sm">
        <Button variant="ghost" size="sm" disabled={!!busy} onClick={back}>
          <ArrowLeft className="size-4" />
          Connections
        </Button>
        <header className="flex items-center gap-3">
          <div className="rounded-xl bg-primary/10 p-3 text-primary">
            <ShieldCheck />
          </div>
          <div>
            <h2 className="text-xl font-semibold tracking-tight">
              Cloud sync
            </h2>
            <p className="text-muted-foreground">
              {owner
                ? email
                : "Sign in with a personal account to use Cloud sync."}
            </p>
          </div>
        </header>
        {owner && (
          <fieldset disabled={!!busy} className="min-w-0 space-y-4">
            <div className="grid grid-cols-2 rounded-lg bg-muted p-1">
              {(["save", "restore"] as const).map((m) => (
                <Button
                  key={m}
                  aria-pressed={m === mode}
                  variant="ghost"
                  className={m === mode ? "bg-background shadow-sm" : ""}
                  onClick={() => change(m)}
                >
                  {m === "save" ? (
                    <>
                      <CloudUpload className="size-4" />
                      Save backup
                    </>
                  ) : (
                    <>
                      <CloudDownload className="size-4" />
                      Restore
                    </>
                  )}
                </Button>
              ))}
            </div>
            {saving ? (
              <p className="text-muted-foreground">
                Save a copy of selected connections and credentials. Changes
                stay local until you save another backup.
              </p>
            ) : rows.length ? (
              <div className="flex items-center gap-2">
                <select
                  aria-label="Backup date"
                  className="h-9 min-w-0 flex-1 rounded-md border bg-background px-2"
                  value={id}
                  onChange={(e) => {
                    reset();
                    setId(e.target.value);
                  }}
                >
                  {rows.map((r) => (
                    <option key={r.id} value={r.id}>
                      {new Date(r.updated_at).toLocaleString()} ·{" "}
                      {r.name.startsWith("rexadb:v1:")
                        ? "Encrypted backup"
                        : r.name}
                    </option>
                  ))}
                </select>
                <Button
                  size="icon"
                  variant="ghost"
                  aria-label="Delete cloud backup"
                  onClick={() => setDeleting(!deleting)}
                >
                  <Trash2 className="size-4" />
                </Button>
              </div>
            ) : (
              !busy &&
              !error && (
                <p>No backups yet. Save one from a device with connections.</p>
              )
            )}
            {deleting ? (
              <div className="space-y-3 rounded-lg border p-4">
                <p>
                  Permanently delete this cloud copy? Local connections will
                  stay on this device.
                </p>
                <Button
                  variant="destructive"
                  onClick={() =>
                    void run(
                      "Deleting…",
                      "Could not delete or refresh backups.",
                      async () => {
                        const { error } = await (
                          await client()
                        ).rpc("delete_cloud_connection", { p_id: id });
                        if (error) throw error;
                        reset();
                        await list();
                      },
                    )
                  }
                >
                  Delete backup
                </Button>{" "}
                <Button variant="ghost" onClick={() => setDeleting(false)}>
                  Cancel
                </Button>
              </div>
            ) : (
              <>
                {(saving || preview.length > 0) && (
                  <section className="overflow-hidden rounded-xl border">
                    <div className="flex items-center justify-between bg-muted/40 px-4 py-2 font-medium">
                      {selected.length} of {items.length} selected
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={!available.length}
                        onClick={() =>
                          setSelected(
                            selected.length === available.length
                              ? []
                              : available,
                          )
                        }
                      >
                        {selected.length === available.length
                          ? "Clear"
                          : "Select all"}
                      </Button>
                    </div>
                    <div className="max-h-52 divide-y overflow-auto">
                      {items.map((c, i) => (
                        <label
                          key={i}
                          className="flex items-center gap-3 px-4 py-3 hover:bg-muted/40"
                        >
                          <input
                            type="checkbox"
                            disabled={!available.includes(i)}
                            checked={selected.includes(i)}
                            onChange={(e) =>
                              setSelected(
                                e.target.checked
                                  ? [...selected, i]
                                  : selected.filter((n) => n !== i),
                              )
                            }
                          />
                          <span className="flex-1 truncate">{c.name}</span>
                          <span className="text-xs text-muted-foreground">
                            {available.includes(i)
                              ? c.connectionType
                              : "Already on device"}
                          </span>
                        </label>
                      ))}
                      {!items.length && (
                        <p className="p-4">
                          No saved connections on this device.
                        </p>
                      )}
                    </div>
                  </section>
                )}
                {(saving || row) && (
                  <form
                    className="space-y-3"
                    onSubmit={(e) => {
                      e.preventDefault();
                      if (ready) submit();
                    }}
                  >
                    {!preview.length && (
                      <div className="space-y-3 rounded-xl border p-4">
                        <h3 className="flex items-center gap-2 font-medium">
                          <LockKeyhole className="size-4" />
                          {saving
                            ? "Encrypt on this device"
                            : "Unlock on this device"}
                        </h3>
                        <p className="text-xs leading-relaxed text-muted-foreground">
                          {saving
                            ? "Use a unique passphrase of at least 12 characters. Store it safely. RexaDB can’t recover it."
                            : "Enter the passphrase used for this backup to preview connections."}
                        </p>
                        <Input
                          aria-label="Backup passphrase"
                          type="password"
                          autoComplete="off"
                          placeholder="Backup passphrase"
                          value={pass}
                          onChange={(e) => setPass(e.target.value)}
                        />
                        {saving && (
                          <Input
                            aria-label="Confirm passphrase"
                            type="password"
                            autoComplete="off"
                            placeholder="Confirm passphrase"
                            value={confirm}
                            onChange={(e) => setConfirm(e.target.value)}
                          />
                        )}
                        {saving && confirm && confirm !== pass && (
                          <p className="text-xs text-destructive">
                            Passphrases don’t match.
                          </p>
                        )}
                      </div>
                    )}
                    <Button
                      className="w-full"
                      type="submit"
                      disabled={!ready || !!busy}
                    >
                      {busy ||
                        (saving
                          ? "Encrypt and save"
                          : preview.length
                            ? "Restore selected"
                            : "Preview backup")}
                    </Button>
                  </form>
                )}
              </>
            )}
            {error && (
              <p role="alert" className="text-destructive">
                {error}
              </p>
            )}
            {notice && (
              <p role="status" className="rounded-md bg-primary/10 p-3">
                {notice}
              </p>
            )}
          </fieldset>
        )}
      </div>
    </div>
  );
}
