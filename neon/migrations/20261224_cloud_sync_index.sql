-- Only opaque per-account IDs are readable before decrypting a snapshot.
ALTER TABLE public.cloud_connections ADD COLUMN IF NOT EXISTS sync_ids uuid[];

CREATE OR REPLACE FUNCTION public.save_indexed_snapshot(
    p_name text, p_encrypted_connection text, p_iv text, p_salt text,
    p_sort_order integer, p_sync_ids uuid[]
) RETURNS uuid LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    owner_id uuid := public.auth_uid();
    snapshot_id uuid;
BEGIN
    IF owner_id IS NULL OR coalesce(cardinality(p_sync_ids), 0) = 0
       OR cardinality(p_sync_ids) <> (SELECT count(DISTINCT id) FROM unnest(p_sync_ids) AS ids(id))
    THEN RAISE EXCEPTION 'Invalid snapshot index'; END IF;
    INSERT INTO public.cloud_connections
        (user_id,name,encrypted_connection,iv,salt,sort_order,sync_ids)
    VALUES (owner_id,p_name,p_encrypted_connection,p_iv,p_salt,p_sort_order,p_sync_ids)
    ON CONFLICT (user_id,name) DO UPDATE SET
        encrypted_connection=EXCLUDED.encrypted_connection,iv=EXCLUDED.iv,
        salt=EXCLUDED.salt,sync_ids=EXCLUDED.sync_ids,updated_at=now()
    RETURNING id INTO snapshot_id;
    RETURN snapshot_id;
END $$;

REVOKE ALL ON FUNCTION public.save_indexed_snapshot(text,text,text,text,integer,uuid[]) FROM PUBLIC, anonymous;
GRANT EXECUTE ON FUNCTION public.save_indexed_snapshot(text,text,text,text,integer,uuid[]) TO authenticated;
