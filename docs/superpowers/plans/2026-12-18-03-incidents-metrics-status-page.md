# RelayPulse Plan 3: Incidents, Metrics/Rollups, Public Status Page — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Drive incident lifecycles automatically from monitor state transitions, expose incident management and monitor latency/uptime metrics APIs, maintain 90-day daily rollups (with 30-day raw check retention), and serve the cached public Status Page (`/api/v1/public/status/{org_slug}`).

**Architecture:** Extends the `transitions::handle_transition` seam from Plan 2 to open/resolve `incidents` atomically inside the worker transaction. Adds a `relaypulse_public` read-only DB role (`db::with_public`) so RLS itself enforces that public status page queries only ever see `status_page_enabled = true` orgs, `is_public = true` monitors, and `is_public = true` incident updates. Metrics use PostgreSQL `percentile_cont` over `check_results` for `24h`/`7d`/`30d` and `monitor_daily_rollups` for `90d`.

**Tech Stack:** Rust, axum, sqlx, Postgres 16. Builds on Plan 1 (`AuthContext`, `with_org`, `can`, `ApiError`, cursor helpers in `extract.rs`) and Plan 2 (`with_worker`, `transitions`, `scheduler`, `monitors`, `check_results`).

**Spec:** `docs/spec/product-and-architecture.md` (2.3, 3.1, 3.3, 4.2, 4.3, 5.1, 5.2, 6, 7) and `docs/superpowers/specs/2026-12-18-relaypulse-design.md`.

## Global Constraints
- Partial unique index `uq_one_open_incident_per_monitor` on `incidents (monitor_id) WHERE status IN ('open', 'acknowledged')`.
- Incident statuses: `open | acknowledged | resolved`; severities: `minor | major | critical` (default `major`).
- RBAC: `incidents` read and `monitors/:id/metrics` require `Viewer+` (`AuthContext` membership); `ack` and `updates` require `Developer+` (`Action::IncidentAck`); toggling `status_page_enabled` requires `Admin+` (`Action::StatusPageConfig`).
- Public status page `/api/v1/public/status/{org_slug}` is unauthenticated, returns `404` when `status_page_enabled = false`, and sets `Cache-Control: public, s-maxage=30, stale-while-revalidate=60`.
- All request-path queries go through `db::with_org`; worker queries through `db::with_worker`; public status queries through `db::with_public`.
- Errors RFC 7807; list endpoints cursor-paginated.

---

### Task 1: Incidents & daily rollups schema, `relaypulse_public` role, RLS
**Files:** Create `migrations/0005_incidents_rollups.sql`, `apps/api/tests/incidents_schema.rs`; Modify `apps/api/src/db.rs`.
**Interfaces:**
- Produces tables `incidents`, `incident_updates` (with `organization_id` for RLS), and `monitor_daily_rollups` (with `organization_id` for RLS) per spec 5.1, plus `uq_one_open_incident_per_monitor` (spec 5.2) and `idx_incidents_org_opened` / `idx_incident_updates_incident`.
- Produces `relaypulse_public` NOLOGIN role (granted to `current_user`, `SELECT`-only on `organizations`, `monitors`, `incidents`, `incident_updates`, `monitor_daily_rollups`) with RLS policies restricting reads to `status_page_enabled = true` and `is_public = true`.
- Grants `relaypulse_app` and `relaypulse_worker` appropriate privileges and RLS policies on the new tables.
- Produces `pub async fn with_public(pool: &PgPool) -> Result<Transaction<'static, Postgres>, sqlx::Error>` and extends `self_check`.
- **Tests:** `uq_one_open_incident_per_monitor_enforced`, `resolved_incident_allows_new_open_incident`, `app_role_sees_only_own_org_incidents`, `worker_can_insert_and_resolve_incidents`, `public_role_hides_disabled_org_and_private_monitors`, `public_role_hides_private_incident_updates`, `with_public_sets_current_user`.
- **Commit:** `feat(db): incidents, incident_updates, monitor_daily_rollups, public role`.

### Task 2: Incident lifecycle in `transitions::handle_transition`
**Files:** Modify `apps/api/src/transitions.rs`, `apps/api/src/scheduler.rs`; Create `apps/api/tests/incident_transitions.rs`.
**Interfaces:**
- Extends `handle_transition` to accept `root_cause: Option<&str>` (derived from `CheckResult`: e.g. `"HTTP 503"`, `"timeout"`, `"dns_error"`, `"assertion_failed"`).
- `Transition::OpenedDown`: inserts `open` incident (`ON CONFLICT DO NOTHING` on `uq_one_open_incident_per_monitor`).
- `Transition::Recovered`: updates `open`/`acknowledged` incident for `monitor_id` to `resolved`, sets `resolved_at = now()`, computes `mttr_seconds`.
- **Tests:** `two_fails_open_incident_with_root_cause`, `recovery_resolves_open_incident_and_sets_mttr`, `recovery_resolves_acknowledged_incident`, `repeated_fails_do_not_duplicate_open_incident`, `new_outage_after_recovery_opens_second_incident`, `blocked_ssrf_does_not_open_incident`.
- **Commit:** `feat(api): open and resolve incidents on monitor transitions`.

### Task 3: Incident CRUD / ack / timeline updates endpoints
**Files:** Create `apps/api/src/routes/incidents.rs`, `apps/api/tests/incidents.rs`; Modify `apps/api/src/routes/mod.rs`.
**Interfaces:**
- `GET /api/v1/orgs/{org_id}/incidents?status=&monitor_id=&cursor=&limit=` (`Viewer+`, cursor-paginated).
- `GET /api/v1/orgs/{org_id}/incidents/{incident_id}` (`Viewer+`, returns incident + `updates` timeline).
- `POST /api/v1/orgs/{org_id}/incidents/{incident_id}/ack` (`Developer+`, `Action::IncidentAck`; transitions `open -> acknowledged`, sets `acknowledged_at`/`acknowledged_by`; `409` if `resolved`; idempotent if already `acknowledged`).
- `POST /api/v1/orgs/{org_id}/incidents/{incident_id}/updates` (`Developer+`, `Action::IncidentAck`; validates non-empty `message <= 2000` chars, `is_public` default `true`, inserts `incident_updates`).
- **Tests:** `viewer_can_list_and_get_incidents`, `viewer_cannot_ack_or_post_update_403`, `developer_can_ack_open_incident`, `ack_resolved_incident_returns_409`, `developer_can_post_public_and_internal_updates`, `cross_org_incident_is_404`, `cursor_pagination_incidents`.
- **Commit:** `feat(api): incident list, detail, ack, and updates endpoints`.

### Task 4: Monitor metrics endpoint (`uptime %`, `p50/p95/p99`, series)
**Files:** Create `apps/api/src/metrics.rs`, `apps/api/tests/metrics.rs`; Modify `apps/api/src/routes/monitors.rs`, `apps/api/src/lib.rs`.
**Interfaces:**
- `GET /api/v1/orgs/{org_id}/monitors/{monitor_id}/metrics?window=24h|7d|30d|90d` (`Viewer+`).
- Computes `uptime_pct` (excluding `blocked_ssrf` from denominator; `null` if 0 checks), `avg_latency_ms`, `p50_latency_ms`, `p95_latency_ms`, `p99_latency_ms`, `total_checks`, `successful_checks`, and `series` (hourly/daily buckets). Uses `check_results` for `24h`/`7d`/`30d` and `monitor_daily_rollups` (plus today's live checks) for `90d`.
- **Tests:** `metrics_24h_computes_uptime_and_percentiles`, `metrics_excludes_blocked_ssrf_from_uptime`, `metrics_empty_monitor_returns_zero_counts_null_uptime`, `metrics_90d_uses_daily_rollups`, `metrics_invalid_window_400`, `metrics_cross_org_404`.
- **Commit:** `feat(api): monitor metrics endpoint`.

### Task 5: Daily rollup aggregation & 30-day check retention purge
**Files:** Create `apps/api/src/rollups.rs`, `apps/api/tests/rollups.rs`; Modify `apps/api/src/lib.rs`, `apps/api/src/scheduler.rs`, `apps/api/src/config.rs`, `apps/api/src/main.rs`.
**Interfaces:**
- `pub async fn aggregate_day(pool: &PgPool, day: NaiveDate) -> Result<u64, sqlx::Error>` (idempotent `INSERT ... ON CONFLICT (monitor_id, day) DO UPDATE` via `with_worker`).
- `pub async fn purge_expired_checks(pool: &PgPool, retention_days: i32) -> Result<u64, sqlx::Error>` (deletes `check_results` older than `retention_days`, default 30; grants `DELETE` on `check_results` to `relaypulse_worker` in `0005` or `0006`).
- Periodic background task in `main.rs` (configurable via `ROLLUP_INTERVAL_SECS`, default 3600s, when scheduler enabled).
- **Tests:** `aggregate_day_computes_counts_avg_p95_and_downtime`, `aggregate_day_is_idempotent`, `purge_expired_checks_deletes_only_older_than_retention`.
- **Commit:** `feat(api): daily rollup aggregation and check retention purge`.

### Task 6: Public status page & `status_page_enabled` org setting
**Files:** Create `apps/api/src/routes/public_status.rs`, `apps/api/tests/public_status.rs`; Modify `apps/api/src/routes/mod.rs`, `apps/api/src/routes/orgs.rs`, `README.md`.
**Interfaces:**
- `GET /api/v1/public/status/{org_slug}` (unauthenticated, uses `db::with_public`, sets `Cache-Control: public, s-maxage=30, stale-while-revalidate=60`):
  - Returns `404` if org does not exist or `status_page_enabled = false`.
  - Returns `organization { name, slug }`, `overall_status` (`operational | partial_degradation | major_outage`), `monitors` (only `is_public = true`, with current status and 90-day daily rollup bars), and `incidents` (recent public incidents with `is_public = true` updates only).
- `PATCH /api/v1/orgs/{org_id}` (or existing org update route in `orgs.rs`): allow `Admin+` (`Action::StatusPageConfig`) to update `status_page_enabled`.
- **Tests:** `disabled_status_page_returns_404`, `unknown_slug_returns_404`, `enabled_status_page_sets_cache_control_and_hides_private_monitors`, `private_incident_updates_are_excluded`, `overall_status_reflects_down_and_degraded_monitors`, `admin_can_enable_status_page_developer_403`.
- **Commit:** `feat(api): public status page endpoint and org toggle`.
