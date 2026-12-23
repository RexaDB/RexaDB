-- Apply as one transaction on the October import, before enabling clients.
CREATE SCHEMA IF NOT EXISTS rexa_private;
REVOKE ALL ON SCHEMA rexa_private FROM PUBLIC;
CREATE TABLE IF NOT EXISTS rexa_private.account_import (
  old_id uuid PRIMARY KEY, new_id uuid UNIQUE NOT NULL, original_email text NOT NULL
);
DO $migration$
DECLARE t text;
BEGIN
  IF EXISTS (SELECT 1 FROM rexa_private.account_import) THEN RETURN; END IF;
  INSERT INTO rexa_private.account_import
    SELECT p.id,u.id,lower(u.email) FROM public.profiles p
    JOIN neon_auth."user" u ON lower(p.email)=lower(u.email)
    WHERE u."createdAt" BETWEEN '2026-10-14 22:01:28+00' AND '2026-10-14 22:04:32+00'
      AND p.id<>u.id;
  IF (SELECT count(*) FROM rexa_private.account_import) <> 87
    OR EXISTS (SELECT FROM public.cloud_connections)
  THEN RAISE EXCEPTION 'Unexpected import or encrypted snapshots present. Review ownership manually.'; END IF;
  FOREACH t IN ARRAY ARRAY['app_errors','billing_customers','notifications','user_roles','user_settings_sync','user_subscriptions'] LOOP
    EXECUTE format('UPDATE public.%I SET user_id=m.new_id FROM rexa_private.account_import m WHERE user_id=m.old_id',t);
  END LOOP;
  UPDATE public.community_themes SET author_id=m.new_id FROM rexa_private.account_import m WHERE author_id=m.old_id;
  UPDATE public.profiles SET id=m.new_id FROM rexa_private.account_import m WHERE id=m.old_id;
END $migration$;

CREATE OR REPLACE FUNCTION public.auth_uid() RETURNS uuid
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
  SELECT u.id FROM neon_auth."user" u
  LEFT JOIN rexa_private.account_import m ON u.id=m.new_id
  WHERE u.id=coalesce(nullif(auth.user_id(),''),nullif(current_setting('request.jwt.claims',true),'')::jsonb->>'sub',nullif(current_setting('request.jwt.claim.sub',true),''),nullif(current_setting('app.current_user_id',true),''))::uuid
    AND u."emailVerified" AND (m.old_id IS NULL OR lower(u.email)=m.original_email)
$$;
CREATE OR REPLACE FUNCTION public.save_cloud_connection(p_name text, p_encrypted_connection text, p_iv text, p_salt text, p_sort_order integer DEFAULT NULL::integer, p_id uuid DEFAULT NULL::uuid)
 RETURNS uuid
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'public'
AS $function$
declare
  v_user_id uuid := public.auth_uid();
  v_id uuid;
begin
  if v_user_id is null then
    raise exception 'Missing user id';
  end if;

  if p_id is null then
    insert into public.cloud_connections (user_id, name, encrypted_connection, iv, salt, sort_order)
    values (v_user_id, p_name, p_encrypted_connection, p_iv, p_salt, p_sort_order)
    on conflict (user_id, name) do update
      set encrypted_connection = excluded.encrypted_connection,
          iv = excluded.iv,
          salt = excluded.salt,
          sort_order = excluded.sort_order,
          updated_at = now()
    returning id into v_id;
  else
    insert into public.cloud_connections (id, user_id, name, encrypted_connection, iv, salt, sort_order)
    values (p_id, v_user_id, p_name, p_encrypted_connection, p_iv, p_salt, p_sort_order)
    on conflict (id) do update
      set name = excluded.name,
          encrypted_connection = excluded.encrypted_connection,
          iv = excluded.iv,
          salt = excluded.salt,
          sort_order = excluded.sort_order,
          updated_at = now()
    where cloud_connections.user_id = v_user_id
    returning id into v_id;
    if v_id is null then raise exception 'Connection unavailable'; end if;
  end if;

  return v_id;
end;
$function$;
GRANT SELECT ON public.cloud_connections, public.profiles, public.user_settings_sync,
  public.user_roles, public.user_subscriptions, public.notifications, public.community_themes TO authenticated;
GRANT INSERT, UPDATE ON public.profiles TO authenticated;
GRANT DELETE ON public.community_themes TO authenticated;
