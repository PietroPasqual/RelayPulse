# RelayPulse Plan 4: Webhook Engine, HMAC Dual-Secret, Backoff, DLQ, Circuit Breaker & TLS Expiry — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the resilient webhook engine (`webhook_endpoints`, `webhook_events`, `webhook_deliveries`, `webhook_delivery_attempts`) with HMAC-SHA256 dual-secret signing, SSRF-guarded delivery, exponential backoff + jitter, DLQ, circuit breaker, and TLS certificate expiry (`cert.expiring`) events.

**Architecture:** Pure, unit-tested modules (`webhook_crypto`, `backoff`) feed a Postgres-backed transactional queue (`FOR UPDATE SKIP LOCKED` with `locked_until` lease + sweeper) under `relaypulse_worker`. Domain events (`incident.opened`, `incident.acknowledged`, `incident.updated`, `incident.resolved`, `monitor.degraded`, `cert.expiring`, `webhook.test`) are persisted as immutable `webhook_events` and fanned out to subscribed active endpoints in the same transaction.

**Tech Stack:** Rust, axum, sqlx, reqwest (rustls, no redirects), tokio, `hmac`, `sha2`, `hex`, `rand`, `x509-parser` (or `tokio-rustls` / `rustls` peer certs); Postgres 16.

**Spec:** `docs/spec/product-and-architecture.md` (2.3, 3.1, 3.2, 3.4, 4.4, 5.1, 5.2, 6, 7, 8.5) and `docs/superpowers/specs/2026-12-18-relaypulse-design.md`.

## Global Constraints
- Headers: `X-RelayPulse-Delivery-Id`, `X-RelayPulse-Event`, `X-RelayPulse-Timestamp`, `X-RelayPulse-Signature` (`t=<ts>,v1=<hex>[,v1=<prev>]`), signed over `"<ts>.<raw_body>"`.
- Retries: 7 attempts total (1st immediate, then 10s, 30s, 2m, 10m, 1h, 6h with ±20% jitter); final failure -> `dead_letter`.
- Circuit breaker: 25 consecutive `dead_letter` deliveries in 24h -> endpoint `auto_disabled`.
- Delivery HTTP: `POST`, SSRF-guarded (`resolve_checked` + DNS pinning), no `3xx` redirects, `10s` timeout, response body preview capped at `64 KB`; `FAILED_SSRF` moves directly to `dead_letter` without retry.
- Secrets: AES-256-GCM encrypted at rest via `HeaderCipher`; plaintext shown only on creation / rotation (`Admin+` for `rotate-secret`); 24h default grace period (`previous_secret_encrypted`, `secret_grace_until`).
- All request-path queries go through `db::with_org`; worker queries through `db::with_worker`.

---

### Task 1: Webhook schema, indexes, and RLS
**Files:** Create `migrations/0006_webhooks.sql`, `apps/api/tests/webhooks_schema.rs`.
**Interfaces:**
- Tables `webhook_endpoints`, `webhook_events`, `webhook_deliveries`, `webhook_delivery_attempts` per spec 5.1 + `organization_id` on `webhook_deliveries` and `webhook_delivery_attempts` for RLS, plus `idx_webhook_deliveries_queue` (spec 5.2) and `idx_webhook_deliveries_locked` for lease sweeper.
- Grants & RLS for `relaypulse_app` (tenant-scoped) and `relaypulse_worker` (cross-tenant queue processing).
- **Tests:** `idx_webhook_deliveries_queue_constraints`, `app_role_sees_only_own_org_webhooks`, `worker_can_claim_and_record_attempts`, `invalid_endpoint_status_rejected`.
- **Commit:** `feat(db): webhook endpoints, events, deliveries, attempts`.

### Task 2: Pure HMAC-SHA256 signing & exponential backoff with jitter
**Files:** Create `apps/api/src/webhook_crypto.rs`, `apps/api/src/backoff.rs`, `apps/api/tests/webhook_crypto.rs`, `apps/api/tests/backoff.rs`; Modify `apps/api/Cargo.toml` (`hmac`, `sha2`, `hex`, `rand`), `apps/api/src/lib.rs`.
**Interfaces:**
- `webhook_crypto`: `generate_secret() -> String` (`whsec_...`), `sign_payload(secret: &str, timestamp: i64, body: &[u8]) -> String`, `build_signature_header(timestamp: i64, primary: &str, previous: Option<&str>, body: &[u8]) -> String`, `verify_signature(header: &str, secret: &str, body: &[u8], now: i64, tolerance_secs: i64) -> bool`.
- `backoff`: `MAX_ATTEMPTS: u32 = 7`, `next_delay(attempt_number: u32, jitter_factor: f64) -> Option<Duration>` (for attempts 1..=6 returning 10s, 30s, 2m, 10m, 1h, 6h ±20%; `None` on attempt 7).
- **Tests:** `sign_and_verify_roundtrip`, `dual_secret_header_verifies_both_keys`, `expired_timestamp_rejected`, `tampered_body_rejected`, `backoff_schedule_matches_spec_within_jitter_bounds`, `attempt_7_returns_none_for_dlq`.
- **Commit:** `feat(api): webhook hmac signing and backoff schedule`.

### Task 3: Webhook endpoint CRUD, secret rotation, and `webhook.test`
**Files:** Create `apps/api/src/routes/webhooks.rs`, `apps/api/tests/webhooks.rs`; Modify `apps/api/src/routes/mod.rs`.
**Interfaces:**
- `POST /api/v1/orgs/{org_id}/webhooks` (`Developer+`, validates SSRF on `url` & subscribed events, encrypts generated secret, returns secret once).
- `GET /api/v1/orgs/{org_id}/webhooks` (`Viewer+`, never returns encrypted secrets).
- `PATCH /api/v1/orgs/{org_id}/webhooks/{endpoint_id}` (`Developer+`, updates `url`, `subscribed_events`, `status` active/paused).
- `DELETE /api/v1/orgs/{org_id}/webhooks/{endpoint_id}` (`Developer+`).
- `POST /api/v1/orgs/{org_id}/webhooks/{endpoint_id}/rotate-secret` (`Admin+`, `Action::WebhookSecret`, moves current secret to `previous_secret_encrypted`, sets `secret_grace_until` default 24h, returns new secret once).
- `POST /api/v1/orgs/{org_id}/webhooks/{endpoint_id}/test` (`Developer+`, creates `webhook.test` event + delivery for that endpoint).
- **Tests:** `developer_creates_lists_patches_deletes_webhook`, `viewer_cannot_write_webhook_403`, `developer_cannot_rotate_secret_403`, `admin_rotates_secret_with_grace_period`, `create_rejects_ssrf_url_400`, `test_endpoint_enqueues_delivery`, `cross_org_webhook_is_404`.
- **Commit:** `feat(api): webhook endpoint crud, secret rotation, and test trigger`.

### Task 4: Event fan-out & wiring into incident/monitor lifecycle
**Files:** Create `apps/api/src/webhook_events.rs`, `apps/api/tests/webhook_fanout.rs`; Modify `apps/api/src/transitions.rs`, `apps/api/src/routes/incidents.rs`, `apps/api/src/lib.rs`.
**Interfaces:**
- `emit_event(tx: &mut Transaction<'_, Postgres>, org_id: Uuid, env: Env, event_type: &str, data: Value) -> Result<Uuid, sqlx::Error>`: inserts `webhook_events` and fans out `webhook_deliveries` (`status = 'pending'`) to all `active` endpoints in that org + env subscribed to `event_type`.
- Wired into `transitions::handle_transition` (`incident.opened`, `incident.resolved`, `monitor.degraded`) and `routes/incidents.rs` (`incident.acknowledged`, `incident.updated`).
- **Tests:** `fanout_targets_only_matching_org_env_and_subscribed_active_endpoints`, `incident_opened_and_resolved_emit_events`, `incident_ack_and_update_emit_events`, `paused_or_disabled_endpoints_skipped`.
- **Commit:** `feat(api): webhook event fan-out on incident and monitor transitions`.

### Task 5: Webhook delivery worker, lease sweeper, and circuit breaker
**Files:** Create `apps/api/src/webhook_worker.rs`, `apps/api/tests/webhook_worker.rs`; Modify `apps/api/src/lib.rs`, `apps/api/src/main.rs`, `apps/api/src/config.rs`, `README.md`.
**Interfaces:**
- `claim_deliveries(pool: &PgPool, limit: i64) -> Result<Vec<ClaimedDelivery>, sqlx::Error>` (`FOR UPDATE SKIP LOCKED`, `status = 'processing'`, `locked_until = now() + 60s`).
- `reclaim_expired_leases(pool: &PgPool) -> Result<u64, sqlx::Error>` (sweeps `processing` with `locked_until < now()` back to `retrying`).
- `deliver_one`: SSRF check (`FAILED_SSRF` -> `dead_letter` immediately), dual-secret HMAC signature (`secret_grace_until > now()`), `POST` with `10s` timeout, no redirects, `64 KB` response preview, records `webhook_delivery_attempts` (masking sensitive headers), updates delivery (`delivered` / `retrying` with backoff / `dead_letter`), and triggers circuit breaker (`auto_disabled` on 25 consecutive `dead_letter`s in 24h).
- Wired into `main.rs` when `SCHEDULER_ENABLED=true`.
- **Tests:** `deliver_200_signs_valid_hmac_and_marks_delivered`, `dual_secret_during_grace_period_sends_two_signatures`, `503_schedules_retry_with_backoff`, `7th_failure_moves_to_dead_letter`, `ssrf_target_moves_directly_to_dead_letter_without_retry`, `circuit_breaker_disables_after_25_dlq_in_24h`, `concurrent_claims_never_double_deliver`, `expired_lease_is_reclaimed`.
- **Commit:** `feat(api): webhook delivery worker, lease sweeper, and circuit breaker`.

### Task 6: TLS certificate expiry monitoring (`cert.expiring`)
**Files:** Create `apps/api/src/tls_check.rs`, `apps/api/tests/tls_check.rs`; Modify `apps/api/Cargo.toml` (`tokio-rustls`, `x509-parser`), `apps/api/src/checker.rs`, `apps/api/src/scheduler.rs`, `apps/api/src/lib.rs`.
**Interfaces:**
- Extracts peer leaf certificate `not_after` during HTTPS checks (or dedicated TLS handshake hook on the SSRF-pinned `SocketAddr`), computes days remaining, populates `tls_ms` on `CheckResult`, and emits `cert.expiring` once per `(monitor_id, threshold_bucket)` when `<= 14` or `<= 7` days remain (deduped via `monitors.last_cert_alert_days` or `webhook_events` check).
- **Tests:** `expiring_cert_14_and_7_days_emits_cert_expiring_once`, `healthy_cert_emits_nothing`, `http_monitor_skips_tls_check`.
- **Commit:** `feat(api): tls certificate expiry check and cert.expiring event`.
