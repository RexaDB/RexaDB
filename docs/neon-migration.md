# Supabase → Neon full backend migration (autumn-firefly)

Source: Supabase project `yjdsrmnpbhgfqrubvicz` (via RexaDB MCP `Rexa DB` connection).
Target: Neon project **autumn-firefly-28557969**, branch `production`
(`br-cool-bread-b5syllp3`), database `neondb`, region `aws-us-east-2`, PG 18.

Declared in `neon.ts` (auth + avatars bucket + 10 functions). Local linkage:
`.neon` (gitignored). Skills installed via `neon skills -s neon -s neon-functions`.

## What moved

| Supabase | Neon |
|---|---|
| 16 Supabase `public` tables (496 rows, verified 1:1) + `community_themes` for the marketplace | Same tables, data loaded via one-off `dbmigrate` function (deleted after); themes table included in the source-of-truth migration |
| 4 custom enums, 10 unique constraints, RLS policies, 4 triggers, live RPCs | `neon/migrations/20261015_supabase_full_port.sql` (single source of truth, idempotent) |
| `auth.users` (87 users) | 87 users recreated in Neon Auth (`neon neon-auth user create`). **Passwords cannot transfer** — users sign in via email OTP |
| `avatars` bucket (3 PNGs, ETag-verified) | Neon Object Storage `avatars` bucket |
| 10 edge functions (ported, smoke-tested) | 10 Neon Functions in `neon/functions/*` — see deployment status below |
| `auth.sessions` INSERT webhook | `enforcesessionlimit` sweeper (single-user webhook shape + full sweep; wire a cron trigger) |

## Function slug map (Neon slugs ≤ 20 chars)

| Supabase slug | Neon slug |
|---|---|
| (removed — app is free) | — |
| updates | updates |
| redeem-gift-code | redeemgiftcode (dead upstream: no gift tables — ported verbatim) |
| create-portal-session | createportalsession |
| polar-sponsor-checkout | polarsponsorcheckout |
| subscribe | subscribe |
| stripe-webhook | stripewebhook |
| planetscale-oauth-callback | planetscaleoauthcb |
| planetscale-oauth-refresh | planetscaleoauthref |
| enforce-session-limit | enforcesessionlimit |

## Cutover status (2026-12-23)

Production runs the October full port followed by `neon/migrations/20261223_neon_cutover.sql`.
Apply the latter in one transaction. It maps only the 87 imported identities, keeps
the original IDs in a private schema, and requires verified email for account access.
All 48 settings records and 76 roles joined to the migrated profiles after cutover.
The cloud connections table was empty. Existing encrypted snapshots must never
be reassigned by changing just their database owner because the encrypted payload
also binds the original account ID.

GPUI uses Neon Auth email OTP and the Neon Data API. Sign in again after upgrading.
Cloud sync saves encrypted snapshots on demand. Database contents stay local.
The web client uses neon-js with its Supabase-compatible method adapter.
App endpoints can be overridden in pairs via REXA_NEON_AUTH_URL and
REXA_NEON_DATA_API_URL or NEXT_PUBLIC_NEON_AUTH_URL and NEXT_PUBLIC_NEON_DATA_API_URL.
Keep privileged database connection strings out of client builds.

The updates function is deployed. Both /mac-arm64/latest-mac.yml and
/mac-x64/latest-mac.yml returned 200. No generic mac release exists.
The websearch function is deployed (2026-12-25) for free web search in Ask AI
and workflows. It needs EXA_API_KEY and the 20261225_web_search_usage.sql
migration. WEB_SEARCH_USER_DAILY_LIMIT and WEB_SEARCH_GLOBAL_DAILY_LIMIT set the caps.
Other functions are not deployed. Do not deploy the one-off dbmigrate importer.
Authenticated functions require NEON_DATA_API_URL for the same branch.
PlanetScale OAuth needs the provider secret and registered callback URL.
Polar integrations need new endpoint registration and secrets. The session
sweeper has no schedule. Gift code tables are absent. Neon Auth rejected
tauri://localhost as a trusted origin, so packaged Tauri needs a separate
auth integration before release.

The October counts above are historical. Reconcile source changes and avatar
references with authenticated source access before retiring Supabase. Preserve
support for users connecting their own Supabase projects.
