# Native port: fidelity gaps vs the original app

Audit of the GPUI port (`native/`) against the TypeScript app (`components/`, `app/`, `lib/`, `hooks/`).
Branch `native-fid-audit`, Dec 2026.

**Scope.** This audit leaves out the areas other agents are rewriting: dashboards, notes, workflows,
the schema diagram / ERD / tables list / explain plan / diff table, the SQL editor widget, the AI
prompt bar, settings scrolling and the profile dialog. `rexa-schema` lists and create views were
read but not edited.

**Method.** I compared the code side by side and took screenshots of the native app (a read-only
copy of `sqlite.db`, SQLite connection "Opencode", window 1470×864). The only reference image of
the original is `reference/connections-home.png`, so most visual items come from reading the
code, not from comparing pixels.

**Severity:** **H** = clearly visible or broken, **M** = noticeable, **L** = minor.
Items marked *(fixed)* were fixed on this branch: 71c16f4f (tab pill icon hover), 229496bd (status bar icon hover + amber pending), 92374010 (rail icon hover, EdgeFunctionsIcon, storage nav order).

---

## 1. Tab types and actions with no native implementation

| # | Sev | Original | Native | Difference |
|---|---|---|---|---|
| 1.1 | H | `components/studio/universal-search.tsx` (390 lines), opened from `studio-interface.tsx:820`; keybinding `OPEN_UNIVERSAL_SEARCH` (Cmd+Shift+F); command menu `command-menu.tsx:383` "Search All Tables..." | `rexa-studio/src/shell.rs:97`, `command_menu.rs:162` → `open_simple("universal-search")` | No factory handles a `universal-search` view, so Cmd+Shift+F and the command-menu entry open a tab named "universal-search" that only shows the placeholder *"universal-search" view is not available yet.* (confirmed by screenshot). The original opens a cross-table search **dialog**, not a tab. |
| 1.2 | H | `components/studio/shortcut-navigator.tsx` (260 lines), `use-studio.ts:9286` `OPEN_SHORTCUT_NAVIGATOR` (Cmd+T) | `rexa-studio/src/shell.rs:98` | Cmd+T opens the Keybindings tab instead of the Shortcut Navigator dialog (searchable list of every binding, with Run, "Open Keybindings" and "Open Command Menu" footer actions). The dialog does not exist natively. |
| 1.3 | M | `tab-registry.tsx:1008` `extension-view` → `extension-tab-view.tsx`; `:1033` `extension-panel` → `extension-panel-tab-view.tsx` | `rexa-studio/src/tabs.rs:168-169` (config only) | Both types are registered in the tab config but no factory builds them, so they show the placeholder. Extension webviews / tree views (`extension-webview.tsx`, `extension-tree-view.tsx`) are not ported. |
| 1.4 | M | `studio-shell-sidebar.tsx:489` `ExtensionSidebarSection` (197 lines: installed extension containers, views, tree items) | `rexa-studio/src/sidebar.rs:384` | The Extensions sidebar has only one "Manage Extensions" row. Extension rail entries (`modern-ui-rail.tsx` `extensionRailEntries`) are also missing from `rail.rs:24`. |
| 1.5 | L | `tab-registry.tsx:995` `agent-settings` (no `renderComponent`; header colour `editor-header.tsx:143`) | `tabs.rs:242` maps to `Settings{agent}` → settings "ai" page | Works, but it renders the AI settings section rather than a dedicated view. The original has no body for this tab either, so this is acceptable. |
| 1.6 | L | `create-key` (`studio-main-content.tsx:1764`) | `rexa-providers/src/redis/mod.rs:46` | Implemented for Redis only. On other drivers the explorer's "new key" button (`explorer.rs:644`) would open a placeholder; the original only shows it for Redis. Check that the button is gated. |
| 1.7 | L | `use-studio.ts:9153` `NAVIGATE_DATABASE` | `shell.rs:39-115` | The binding type is not handled: `execute_binding` returns false. There is no native database switcher to call. |
| 1.8 | L | `query-history-view.tsx:453` "Query History Debug Logs" dialog (`history-debug-viewer.tsx`) | – | Not ported. In the original nothing opens this dialog, so it is effectively dead code. |

## 2. Studio shell (rexa-studio)

| # | Sev | Original | Native | Difference |
|---|---|---|---|---|
| 2.1 | M *(fixed)* | `navigation-rail-item.tsx:33-44`: icon in `currentColor`, `hover:text-foreground` | `rail.rs:83-128` | The rail icon kept `muted-foreground` on hover: GPUI svgs don't inherit the parent's text colour, so the `hover(text_color)` on the wrapper had no effect on the icon. **Fixed** with a group hover on the svg. |
| 2.2 | M *(fixed)* | `modern-status-bar.tsx:59` itemClass `hover:text-foreground`; `isAskAIOpen && text-foreground` | `status_bar.rs:35` | Status-bar icons stayed muted on hover and while Ask AI / Threads were active. **Fixed** with a group hover; active items now draw the icon in foreground. |
| 2.3 | M *(fixed)* | `app-header.tsx:229`, `modern-pane-tabs.tsx:62`: inactive pill `hover:text-foreground` (icon follows) | `tab_strip.rs:103` | The icon of an inactive tab pill did not brighten on hover. **Fixed** with a group hover. |
| 2.4 | M *(fixed)* | `modern-status-bar.tsx:91-200`: `pendingChanges + pendingActions` → amber "N pending" (click opens the Review sheet); dirty tabs only → sky "N unsaved" | `status_bar.rs:47-55` | Native added review-queue actions to the dirty-tab count and always showed the sky "N unsaved" item, which could not be clicked. **Fixed:** queued review actions now show the amber "N pending" item (amber-400/300 in dark, 600/500 in light), and clicking it opens the review sheet. Still missing: pending **cell edits** from the grid (`countPendingCellEdits`), because the grid's pending map is not exposed to the studio; and the "Committing…" spinner state. |
| 2.5 | M | `modern-status-bar.tsx:138-170` settings-sync states (syncing / error / synced / ready, tooltip titles) | `status_bar.rs:82-88` | Always shows "Settings not synced" with CloudOff. There are no sync states and no `title` tooltips on any status item. Settings sync is not ported. |
| 2.6 | L | `modern-status-bar.tsx:241` Agents button (Bot icon) | `status_bar.rs` | Missing. It was removed deliberately in commit 44ab9df7. Listed only for completeness. |
| 2.7 | M *(fixed)* | `components/studio/edge-functions-icon.tsx` (custom `EdgeFunctionsIcon`), used by the rail (`modern-ui-rail.tsx:268`), the sidebar (`edge-functions-panel.tsx:94`) and the `edge-function` tab icon (`tab-registry.tsx:157`) | `rail.rs:65`, `sidebar.rs:382`, `tabs.rs:210` | Native used Lucide `square-function`. **Fixed:** added `assets/brand/solar-edge-functions.svg` (same path data) and `icons::S_EDGE_FUNCTIONS`. |
| 2.8 | L *(fixed)* | `storage-panel.tsx:48-67` nav order Files, Settings, Policies | `sidebar.rs:378` | Native order was Files, Policies, Settings. **Fixed.** |
| 2.9 | H | `storage-panel.tsx:100-183`: a "Buckets" section under the nav (refresh, "New bucket" inline create, bucket list that opens `storage-bucket` tabs, "No buckets" empty state, error state) | `sidebar.rs:378` (`render_simple_panel`) | The whole bucket list is missing from the Storage sidebar. Native shows only the three nav rows. |
| 2.10 | H | `edge-functions-panel.tsx:105-170`: a "Functions" list (refresh, loading, "No functions" empty state, each function opens an `edge-function` tab) | `sidebar.rs:382` | The function list is missing. Native shows only "Functions" and "Secrets" nav rows. |
| 2.12 | L | `modern-pane-tabs.tsx:110-128` StudioTooltip "Split Pane" / "Close Pane"; `app-header.tsx:286` Tooltip "Split Pane" | `tab_strip.rs:186-189, 233-245` | No tooltips on the split / close-pane / new-tab buttons. |
| 2.13 | L | `modern-pane-tabs.tsx:93` new-tab and split buttons `rounded hover:bg-white/10` | `tab_strip.rs:154` `small_icon_button` (ghost hover white/6, rounded-lg) | Slightly different hover fill and radius on the pane-strip icon buttons. |
| 2.14 | L | `app-header.tsx:205` pane-group separator `mx-1.5 h-4 w-px bg-foreground/30` between pane groups | `tab_strip.rs:173` | Not drawn. Native never groups tabs by pane in the unsplit strip. This is only visible in the classic layout. |
| 2.15 | L | – | `tab_strip.rs:131`, `tab_strip.rs:107` | Native-only extras that are not in the original: a pin icon on pinned tabs, italic preview tabs, and a right-click tab menu. Harmless but not "exact". |
| 2.16 | M | Placeholder-tab behaviour: an unknown tab type renders nothing (`studio-main-content.tsx`) | `main_content.rs:16-30` `TabPlaceholder` and `tabs.rs:233` fallback icon `S_TABLE` | Unknown tab kinds show a table icon and a "not available yet" body. A tab persisted with an empty kind/name (seen in the screenshot: a nameless pill with a table icon) is restored instead of being dropped. |

## 3. Connections home (rexa-connections)

| # | Sev | Original | Native | Difference |
|---|---|---|---|---|
| 3.1 | M | `connections-header.tsx:268-322`: Supabase, SpacetimeDB **and Neon** buttons are always rendered (dimmed `opacity-60` when inactive) | `home.rs:964-995`: each provider button only appears when that provider has saved accounts | The reference screenshot shows the Neon (green "N") button; the native run with the same DB shows only Supabase. The native drops a header button whenever a provider has no accounts, and it never applies `opacity-60` to inactive logos. |
| 3.2 | L | `connections-header.tsx:271` `title=` tooltips ("Supabase accounts", "Close Supabase", "Settings") | `home.rs:888` (`_title` unused) | Header buttons have no tooltips. |
| 3.3 | L | `connections-header.tsx:259` Activity button (`showActivityButton`) | – | Not ported. It is hidden by default in the original. |
| 3.4 | L | Card connection-string truncation: `…pooler.supabase.com/…` (reference) | `home.rs` card | Native truncates a few characters earlier (`…supabase.com…`). The ellipsis width or char measurement differs slightly. |
| 3.5 | L | `components/shared/provider-accounts/account-chips.tsx` (used by the Supabase / Neon / PlanetScale / SpacetimeDB account screens) | `accounts.rs` | The account-chip strip has no dedicated port. Check that the account screens show the chips. |

## 4. SQL (rexa-sql, not the editor widget)

| # | Sev | Original | Native | Difference |
|---|---|---|---|---|
| 4.1 | H | `tab-registry.tsx:770` `analytics` → `connections/connection-analytics.tsx` → `analytics/dashboard.tsx` (recharts `BarChart` "Queries over time" with trend, right panel "Errors over time" bar chart, Runs table with Runs/History tabs, Connect button) | `rexa-sql/src/analytics_view.rs` | Native is a different, simpler design: 4 metric cards ("Queries recorded / Successful / Errors / Average duration") and a per-day list of horizontal progress bars. It has no charts, no errors panel and no runs/history table. |
| 4.2 | L | `query-history-view.tsx` | `history_view.rs` | Looks close (Logs/Cards, All/System/User, search, Clear, pagination). Not checked pixel by pixel. |

## 5. Settings (rexa-settings, not scrolling)

| # | Sev | Original | Native | Difference |
|---|---|---|---|---|
| 5.1 | L | `settings-view.tsx` sections and options | `view.rs:24-32` | The sections (General, Editor, Themes, AI, MCP, Security, Keybindings, Advanced, Workspace) and option lists match. No gaps found in this pass. `theme-marketplace.tsx` is not ported, but nothing in the original renders it. |

## 6. Providers (rexa-providers)

| # | Sev | Original | Native | Difference |
|---|---|---|---|---|
| 6.1 | M | `tab-registry.tsx` `connect-studio` → `components/studio/connect-studio-view.tsx` (1128 lines: workspace sign-in, two-factor step, workspace header with audit log `AuditLogList`) | `rexa-providers/src/lib.rs:36-40` → `team::TeamScreen` | Native reuses the Team screen for the Workspace Studio tab, which is a different layout from the original. Compare the two in detail. |
| 6.2 | L | `components/studio/payments/revenue-charts.tsx` (519 lines, recharts) | `payments/mod.rs` `RevenueView` | The revenue charts are simplified. Not verified visually; there is no payments connection in the test DB. |

## 7. Features (import/export, snapshots, advisor)

| # | Sev | Original | Native | Difference |
|---|---|---|---|---|
| 7.1 | L | `import-export-view.tsx:149` `<Input type="file">` | `rexa-features/src/import_export.rs` | Native draws a fake "Choose File  no file selected" row that imitates the browser file input. The original is a styled shadcn `Input`. The text and spacing differ a little. |
| 7.2 | L | `advisor` "requires a PostgreSQL connection" empty state | `advisor.rs` | Matches (screenshot). |

## 8. rexa-ui primitives vs `components/ui/*`

| # | Sev | Original | Native | Difference |
|---|---|---|---|---|
| 8.1 | M | `ui/button.tsx:46-60` `loading` (bouncing dots replace the label) and `progress` (left-to-right fill bar) props, via `button-content.tsx` (191 lines) | `rexa-ui/src/button.rs` | No `loading` or `progress` on `Button`. Every screen that sets them (deploys, uploads, saves) falls back to a plain disabled button or a separate spinner. |
| 8.2 | L | `ui/badge.tsx:26` `link` variant; `[&>svg]:size-3` icon children, `has-data-[icon]` padding | `badge.rs:7-52` | No `Link` variant and no icon children (text only). |
| 8.3 | L | `ui/chart.tsx` (recharts `ChartContainer`, tooltip, legend) | – | No chart primitive. This is why 4.1 and 6.2 use hand-drawn bars. |
| 8.4 | L | `ui/dotm-circular-12.tsx` (dot-matrix spinner) | Used privately in `rexa-ai/src/agents_panel.rs` | Not exported from rexa-ui. The studio's loading spinner (screenshot) is a separate implementation. |
| 8.5 | M | Icons in `currentColor` everywhere (`[&_svg]` inherits hover / active text colour) | `rexa-studio/src/icons.rs:24` `Ico::el`, whose doc says a "transparent colour inherits" | **Not true in GPUI**: `Svg` paints only when its own `text_color` is set (`gpui-pre elements/svg.rs:150-182`), so a transparent colour draws nothing and nothing inherits. Every `ico.el(size, muted)` inside a hoverable row keeps its muted colour on hover. 2.1–2.3 fix the most visible cases. Remaining cases: header nav buttons (`header.rs:160-161`, `codicon` toggles at `header.rs:150`), the connection trigger chevron (`header.rs:204`), the search icon (`header.rs:224`), sidebar rows (`sidebar.rs:124-185`) and explorer square buttons (`explorer.rs:332`). The systematic fix: have `Ico::el` take an optional group and apply `group_hover`. |

## 9. Studio crates not changed here: notes for their owners

- `rexa-schema` lists and create views: read-only review found no glaring gaps. All `database-*` list types in `tab-registry.tsx` have factories (`rexa-schema/src/lists/mod.rs:153-172`, `rexa-providers/src/spacetime.rs:20-22`).
- ERD sidebar (`studio-shell-sidebar.tsx:486` `ErdsPanel`, the saved ERD projects list) → native `sidebar.rs:383` shows a single "New ERD" row. This belongs to the ERD owner.

---

### Counts

| Severity | Total | Fixed on this branch |
|---|---|---|
| High | 5 | 0 |
| Medium | 13 | 5 |
| Low | 22 | 1 |
| **Total** | **40** | **6** |

High items: 1.1 (Universal Search), 1.2 (Shortcut Navigator), 2.9 (Storage buckets list), 2.10 (Edge functions list), 4.1 (Connection analytics).

The audit compared code by sampling, plus screenshots of the shell, Connections home, history, analytics, export and advisor. Every screen is covered at the structural level (screens, tabs, sidebar panels, bindings, status bar, primitives). Pixel-level checks were limited to what the single reference image allowed.
