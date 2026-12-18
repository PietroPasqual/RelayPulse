# RelayPulse Plan 6: Audit Log, API Keys (`rp_live_...`), and Idempotency Keys — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver immutable append-only `audit_logs` with query endpoint, programmatic `rp_live_` API keys (SHA-256 hashed, prefix-indexed, scoped by environment) accepted by `AuthContext`, and `Idempotency-Key` deduplication on replay/bulk-replay endpoints.

**Architecture:** `audit_logs` is enforced append-only at the Postgres privilege level (`relaypulse_app` has `SELECT, INSERT` only, no `UPDATE`/`DELETE`). `AuthContext` supports both JWT/JWKS and `Bearer rp_live_...` API keys seamlessly. `Idempotency-Key` uses `(organization_id, key)` with `request_hash` conflict detection (`409`).

**Spec:** `docs/spec/product-and-architecture.md` (2.3, 2.4, 3.4, 4.5, 5.1, 5.2, 6, 7) and `docs/superpowers/specs/2026-12-18-relaypulse-design.md`.

---

### Task 1: `audit_logs` & `idempotency_keys` schema, grants, and RLS
**Files:** Create `migrations/0008_audit_idempotency.sql`, `apps/api/tests/audit_schema.rs`.
**Interfaces:**
- `audit_logs` (spec 5.1) + `idx_audit_logs_org_time` (spec 5.2); `relaypulse_app` gets `SELECT, INSERT` only (no `UPDATE`/`DELETE`).
- `idempotency_keys` (spec 5.1) with `relaypulse_app` `SELECT, INSERT, DELETE` (for expired overwrite).
- `relaypulse_worker` gets `SELECT, UPDATE` on `api_keys` (for `Bearer rp_live_...` lookup before `app.org_id` is set).
- **Tests:** `app_role_cannot_update_or_delete_audit_logs`, `app_role_sees_only_own_org_audit_logs_and_idempotency`, `idempotency_pk_enforced`.
- **Commit:** `feat(db): audit_logs, idempotency_keys, and append-only RLS`.

### Task 2: Audit Log module, `GET /audit-logs`, and mutation wiring
**Files:** Create `apps/api/src/audit.rs`, `apps/api/src/routes/audit.rs`, `apps/api/tests/audit.rs`; Modify `apps/api/src/lib.rs`, `apps/api/src/routes/mod.rs`, `monitors.rs`, `webhooks.rs`, `deliveries.rs`, `members.rs`.
**Interfaces:**
- `audit::append_audit(tx, entry)` writing immutable rows inside the same transaction as the mutation.
- `GET /api/v1/orgs/{org_id}/audit-logs?action=&resource_type=&cursor=&limit=` (`Admin+`, `Action::AuditRead`).
- **Tests:** `admin_can_list_audit_logs_viewer_and_developer_403`, `mutations_record_immutable_audit_entries`, `cross_org_audit_logs_404`, `cursor_pagination_audit_logs`.
- **Commit:** `feat(api): append-only audit log and query endpoint`.

### Task 3: API Keys (`rp_live_...`) CRUD & Bearer Authentication
**Files:** Create `apps/api/src/routes/api_keys.rs`, `apps/api/tests/api_keys.rs`; Modify `apps/api/src/auth.rs`, `apps/api/src/routes/mod.rs`.
**Interfaces:**
- `POST /api/v1/orgs/{org_id}/api-keys` (`Admin+` any, `Developer` own `dev`/`staging`), returns `rp_live_...` once, stores SHA-256 `key_hash` and `key_prefix`.
- `GET /api/v1/orgs/{org_id}/api-keys` (`Admin+` all, `Developer` own, `Viewer` 403).
- `DELETE /api/v1/orgs/{org_id}/api-keys/{key_id}` (revokes key).
- `AuthContext` accepts `Bearer rp_live_...`, hashes with SHA-256, verifies active & matching `org_id` (`404` if other org, `401` if invalid/revoked), updates `last_used_at`, and records `actor_type = ApiKey`.
- **Tests:** `create_and_authenticate_with_api_key`, `revoked_api_key_returns_401`, `cross_org_api_key_returns_404`, `developer_can_only_manage_own_dev_staging_keys`, `viewer_cannot_manage_api_keys_403`.
- **Commit:** `feat(api): rp_live api keys crud and bearer auth`.

### Task 4: `Idempotency-Key` support on Replay & Bulk Replay
**Files:** Create `apps/api/src/idempotency.rs`, `apps/api/tests/idempotency.rs`; Modify `apps/api/src/lib.rs`, `apps/api/src/routes/deliveries.rs`.
**Interfaces:**
- `Idempotency-Key` header on `POST .../deliveries/{id}/replay` and `POST .../deliveries/bulk-replay`: caches `(response_status, response_body)` keyed by `(organization_id, key)` for 24h; returns cached response on repeat with same `request_hash`, or `409 Conflict` if `request_hash` differs.
- **Tests:** `replay_with_same_idempotency_key_returns_cached_response_without_duplicate`, `same_key_different_payload_returns_409`, `expired_idempotency_key_is_reexecuted`.
- **Commit:** `feat(api): idempotency-key support for replay endpoints`.
