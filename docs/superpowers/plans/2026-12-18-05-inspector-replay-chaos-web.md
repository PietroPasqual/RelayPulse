# RelayPulse Plan 5: Delivery Inspector, Replay/Bulk Replay, Chaos Receiver & Web Dashboard — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Expose the webhook delivery inspector and replay/bulk-replay APIs, add the interactive `/api/demo/receiver/{mode}` chaos receiver, enable CORS for the web app, and build the React + TypeScript dashboard (`apps/web`) covering Monitors, Metrics, Incidents, Webhook Inspector/Replay, Chaos Demo, and the Public Status Page.

**Architecture:** Backend adds `routes/deliveries.rs` (tenant-scoped via `db::with_org`, bulk replay capped at 500 items), `routes/demo.rs` (stateless/in-memory chaos modes), and `CorsLayer` in `lib.rs`. Frontend (`apps/web`) uses React 19, Vite, TypeScript, TanStack Query, and a clean dark observability UI with Vitest + Testing Library tests.

**Spec:** `docs/spec/product-and-architecture.md` (3.2, 3.3, 6, 7, 8.1, 8.5) and `docs/superpowers/specs/2026-12-18-relaypulse-design.md`.

---

### Task 1: Delivery Inspector & Replay / Bulk Replay API
**Files:** Create `apps/api/src/routes/deliveries.rs`, `apps/api/tests/deliveries.rs`; Modify `apps/api/src/routes/mod.rs`.
**Interfaces:**
- `GET /api/v1/orgs/{org_id}/deliveries?status=&event_type=&endpoint_id=&cursor=&limit=` (`Viewer+`, `Action::DeliveryInspect`).
- `GET /api/v1/orgs/{org_id}/deliveries/{delivery_id}` (`Viewer+`, returns delivery + event payload + `attempts`).
- `POST /api/v1/orgs/{org_id}/deliveries/{delivery_id}/replay` (`Developer+`, `Action::DeliveryReplay`, `202 Accepted` with new `pending` delivery `is_replay=true`, `replayed_from_id=delivery_id`).
- `POST /api/v1/orgs/{org_id}/deliveries/bulk-replay` (`Developer+`, `Action::DeliveryReplay`, replays `dead_letter` deliveries matching optional `endpoint_id`/`event_type`/`since_hours`, capped at 500 items, `202 Accepted`).
- **Tests:** `viewer_can_list_and_inspect_deliveries`, `viewer_cannot_replay_403`, `developer_replays_single_delivery`, `bulk_replay_enqueues_dead_letter_and_caps_at_500`, `cross_org_delivery_is_404`, `cursor_pagination_deliveries`.
- **Commit:** `feat(api): delivery inspector and replay/bulk-replay endpoints`.

### Task 2: Demo Chaos Receiver (`/api/demo/receiver/{mode}`)
**Files:** Create `apps/api/src/routes/demo.rs`, `apps/api/tests/demo_receiver.rs`; Modify `apps/api/src/routes/mod.rs`.
**Interfaces:**
- `GET` & `POST` `/api/demo/receiver/{mode}` (`healthy`, `flaky`, `slow`, `down`; unknown -> `404`).
- `healthy`: ~80ms delay, optional `?secret=...` live HMAC verification (`X-RelayPulse-Signature` + `X-RelayPulse-Timestamp`) -> `200 OK` or `401`.
- `flaky`: tracks `X-RelayPulse-Delivery-Id` (or `X-Chaos-Key`) in memory; first 2 attempts return `503`, 3rd+ returns `200 OK`.
- `slow`: 2.5s delay, returns `200 OK`.
- `down`: returns `500`.
- **Tests:** `healthy_returns_200_and_validates_hmac`, `flaky_fails_twice_then_succeeds`, `slow_delays_over_2s`, `down_returns_500`, `unknown_mode_returns_404`.
- **Commit:** `feat(api): demo chaos receiver endpoint`.

### Task 3: CORS configuration in API
**Files:** Modify `apps/api/Cargo.toml` (`tower-http` `cors` feature), `apps/api/src/config.rs`, `apps/api/src/lib.rs`, `apps/api/src/main.rs`, `README.md`, `apps/api/tests/health.rs` (or `cors.rs`).
**Interfaces:**
- `CORS_ORIGIN` optional env var (defaults to permissive `*` or configured origin for dev/portfolio), applied as `CorsLayer` in `app_with_cors` / `app`.
- **Tests:** `cors_preflight_allows_configured_origin`.
- **Commit:** `feat(api): configurable CORS layer`.

### Task 4: Web Frontend Foundation (`apps/web`)
**Files:** Modify `apps/web/package.json`, `apps/web/index.html`, `apps/web/src/main.tsx`, `apps/web/src/App.tsx`; Create `apps/web/src/index.css`, `apps/web/src/api/client.ts`, `apps/web/src/api/types.ts`, `apps/web/src/components/Layout.tsx`, `apps/web/src/App.test.tsx`.
**Interfaces:**
- Installs `@tanstack/react-query` and `lucide-react`.
- Typed API client, auth token + org ID settings bar, dark observability theme, client-side navigation (`Monitors`, `Incidents`, `Webhooks & Inspector`, `Chaos Demo`, `Status Page`).
- **Tests:** Vitest component tests for navigation and org/token configuration.
- **Commit:** `feat(web): app shell, typed api client, and navigation`.

### Task 5: Web Frontend — Monitors, Metrics & Incidents Views
**Files:** Create `apps/web/src/pages/MonitorsPage.tsx`, `apps/web/src/pages/IncidentsPage.tsx`, `apps/web/src/components/LatencyChart.tsx`, `apps/web/src/pages/MonitorsPage.test.tsx`, `apps/web/src/pages/IncidentsPage.test.tsx`.
**Interfaces:**
- Monitors list, create form, pause/resume/delete actions, metrics panel (`uptime_pct`, `p50/p95/p99`, SVG latency chart).
- Incidents list, status filters, detail timeline with Ack and Add Update actions.
- **Commit:** `feat(web): monitors, metrics chart, and incidents views`.

### Task 6: Web Frontend — Webhooks, Delivery Inspector, Chaos Demo & Public Status Page
**Files:** Create `apps/web/src/pages/WebhooksPage.tsx`, `apps/web/src/pages/ChaosPage.tsx`, `apps/web/src/pages/PublicStatusPage.tsx`, `apps/web/src/pages/PublicStatusPage.test.tsx`, `apps/web/src/pages/WebhooksPage.test.tsx`.
**Interfaces:**
- Webhook endpoints CRUD, one-time secret display, secret rotation, test trigger.
- Delivery Inspector table with status/event filters, Bulk Replay button, attempt inspector drawer (masked headers, 64 KB response preview, single Replay).
- Chaos Demo interactive tester (`/api/demo/receiver/{mode}`).
- Public Status Page (`/status/:slug`) with global status banner, 90-day uptime bars, and public incident timeline.
- **Commit:** `feat(web): webhook inspector, replay, chaos demo, and public status page`.
