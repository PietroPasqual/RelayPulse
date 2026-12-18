# RelayPulse — Design (approved 2026-12-18)

Source of truth for product behavior: `docs/spec/product-and-architecture.md` (originally named "PulseHook"). This doc records decisions made on top of it.

## Intent
Full-stack portfolio project: uptime monitoring, resilient webhook delivery with replay, public status page, multi-tenant RBAC. A recruiter should see it working in ~30 seconds (demo chaos receiver, public status page).

## Goals / Non-goals
- Goals: Phases 1 and 2 of the spec, delivered as separate plans, each independently shippable and tested.
- Non-goals: spec section 1.3 (APM, browser synthetic tests, generic broker, billing). Tauri desktop is out.
- Anti-goal: a pretty UI over untested core logic. Core logic is written test-first.

## Approaches considered
1. **Rust API + React web, vertical slices (chosen).** Matches spec stack; pure logic (SSRF, HMAC, backoff, state machine) is unit-testable in isolation.
2. Node/Fastify backend (spec "Plan B"): faster, but loses the Rust differentiator the user wants.
3. Horizontal layers (all DB, then all API, then all UI): late integration risk.

## Decisions (my calls, correctable)
- Name: **RelayPulse** everywhere (headers `X-RelayPulse-*`, API keys `rp_live_`). Spec text saying PulseHook maps 1:1.
- Retries: **7 attempts total**, first immediate; delays 10s, 30s, 2m, 10m, 1h, 6h (±20% jitter); then `dead_letter`. Spec's "6 retries" wording is read as 6 retries after the first attempt.
- Stack as in spec section 8: Axum, Tokio, SQLx, Reqwest (rustls), hmac/sha2, aes-gcm, jsonwebtoken; React + Vite + TS + Tailwind + TanStack Query + Recharts; Postgres (Supabase) with RLS; queue via `FOR UPDATE SKIP LOCKED`.
- Monorepo: `apps/api` (Rust), `apps/web` (React), `migrations/` (SQL).

## Plan order (one plan each)
1. Monorepo scaffold, migrations, auth (JWT/JWKS), orgs, RBAC middleware.
2. Monitors, SSRF guard, check scheduler/worker, anti-flapping state machine.
3. Incidents, metrics/rollups, public status page.
4. Webhook engine: events, fan-out, HMAC + dual-secret, backoff, DLQ, circuit breaker.
5. Dashboard inspector, replay/bulk replay, chaos receiver.
6. Audit log, API keys, idempotency keys.

## Testing
Per spec 8.5: unit tests for SSRF, HMAC, backoff, anti-flapping; integration tests against real Postgres for RBAC matrix, tenant isolation, `SKIP LOCKED` concurrency; E2E smoke via chaos receiver `/flaky`.

## Left to builder
Hosting details, UI visual design, exact migration naming, rate-limit parameters.
