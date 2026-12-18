# RelayPulse Plan 1: Foundation, Auth, Orgs, RBAC — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A running Rust API with Postgres migrations, JWT auth, organizations, members, a tested RBAC matrix and tenant isolation, plus an empty React shell.

**Architecture:** Cargo project `apps/api` (Axum + SQLx). Pure authorization logic lives in `rbac.rs` with no I/O so the whole matrix is unit-tested. Every handler gets an `AuthContext { user_id, org_id, role }` resolved from `organization_members` in the DB, never from JWT claims. Postgres RLS is a second barrier behind explicit `organization_id` filters.

**Tech Stack:** Rust, axum, tokio, sqlx (postgres, `migrate`), jsonwebtoken, serde, thiserror, tower-http; Postgres 16 (docker-compose for local/test); React + Vite + TS (shell only).

**Spec:** `docs/spec/product-and-architecture.md` (sections 2, 5.1, 6, 7) and `docs/superpowers/specs/2026-12-18-relaypulse-design.md`.

## Global Constraints
- Roles: `owner`, `admin`, `developer`, `viewer`; environments: `production`, `staging`, `development`.
- Role and `organization_id` resolved server-side from `organization_members`; never trust client claims.
- Errors are RFC 7807 `application/problem+json`.
- Cursor pagination `?cursor=...&limit=50` on list endpoints.
- At least 1 `owner` per organization, enforced in a DB trigger and in code (`COUNT(owners) <= 1` blocks downgrade/removal).
- API key format `rp_live_<random>`; only `key_prefix` and SHA-256 `key_hash` stored. (Key issuance lands in Plan 6; the table is created here.)
- Cross-org access returns `404`, insufficient role returns `403`, bad credential `401`.

## Review Focus
1. Valid JWT whose user is in no organization: `403`, not 500.
2. Expired / wrong-audience / `alg=none` JWT: `401`.
3. Org slug collision on create: `409` problem+json, not 500.
4. Two concurrent demotions of the last two owners: exactly one succeeds.
5. Malformed UUID in path: `400`/`404` problem+json, not a panic.

---

## File Structure
- `docker-compose.yml` — Postgres 16 for dev/tests.
- `migrations/0001_orgs_members.sql`, `0002_api_keys.sql`, `0003_rls.sql`
- `apps/api/Cargo.toml`, `src/main.rs` (wiring only), `src/config.rs`, `src/error.rs` (problem+json), `src/rbac.rs` (pure), `src/auth.rs` (JWT + extractor), `src/routes/orgs.rs`, `src/routes/members.rs`
- `apps/api/tests/` — integration tests using `#[sqlx::test(migrations = "../../migrations")]`
- `apps/web/` — Vite React TS shell.

### Task 1: API skeleton, config, problem+json errors
**Files:** Create `apps/api/Cargo.toml`, `src/main.rs`, `src/config.rs`, `src/error.rs`, `tests/health.rs`, `docker-compose.yml`, `.gitignore`
**Interfaces:**
- Produces: `pub enum ApiError { Unauthorized, Forbidden, NotFound, Conflict(String), BadRequest(String), Internal }` implementing `IntoResponse` (content-type `application/problem+json`, body `{type,title,status,detail}`); `pub fn app(state: AppState) -> Router`; `pub struct AppState { pub db: PgPool, pub jwt: JwtConfig }`.
- [ ] **Step 1: Failing test** `health_returns_ok` in `tests/health.rs`: `GET /healthz` → 200 body `ok`. Second test `unknown_route_is_problem_json`: `GET /nope` → 404, header `content-type: application/problem+json`.
- [ ] **Step 2:** `cargo test -p relaypulse-api --test health` → FAIL (crate does not compile).
- [ ] **Step 3:** Implement skeleton; `config.rs` reads `DATABASE_URL`, `JWT_JWKS_URL`, `JWT_AUDIENCE`, `BIND_ADDR`. Fallback handler returns `ApiError::NotFound`.
- [ ] **Step 4:** Tests pass.
- [ ] **Step 5:** Commit `feat(api): axum skeleton with problem+json errors`.

### Task 2: Migrations — organizations, members, last-owner invariant
**Files:** Create `migrations/0001_orgs_members.sql`, `apps/api/tests/schema.rs`
**Interfaces:** Produces tables `organizations(id uuid pk, name, slug unique, status_page_enabled bool default false, created_at)` and `organization_members(organization_id, user_id uuid, role text check in 4 roles, invited_by, pk(organization_id,user_id))`; trigger `enforce_min_one_owner` raising on UPDATE/DELETE that would leave 0 owners.
- [ ] **Step 1: Failing tests** in `schema.rs` (sqlx::test): `duplicate_slug_rejected`; `cannot_delete_last_owner`; `cannot_demote_last_owner`; `can_demote_when_second_owner_exists`.
- [ ] **Step 2:** Run → FAIL (no tables).
- [ ] **Step 3:** Write migration. Trigger takes `SELECT ... FOR UPDATE` on the org's owner rows before counting so concurrent demotions serialize (Review Focus 4).
- [ ] **Step 4:** Tests pass. **Step 5:** Commit `feat(db): orgs, members, last-owner trigger`.

### Task 3: RBAC matrix (pure)
**Files:** Create `apps/api/src/rbac.rs`; Test inline `#[cfg(test)]` plus `tests/rbac_matrix.rs`
**Interfaces:** Produces `pub enum Role {Owner,Admin,Developer,Viewer}` (`FromStr`/`Display`, ordered), `pub enum Env {Production,Staging,Development}`, `pub enum Action { OrgDelete, MemberManage, MonitorCreate, MonitorEdit, MonitorDelete, IncidentAck, WebhookWrite, WebhookSecret, DeliveryInspect, DeliveryReplay, ApiKeyManageAll, ApiKeyManageOwn, AuditRead, StatusPageConfig }`, `pub fn can(role: Role, action: Action, env: Env) -> bool`.
- [ ] **Step 1: Failing test** `matrix_matches_spec_2_3`: table-driven over every (role, action, env) with expected values copied from spec section 2.3 (e.g. `can(Developer, MonitorDelete, Production) == false`, `can(Developer, MonitorEdit, Production) == true`, `can(Developer, MonitorCreate, Production) == false`, `can(Viewer, DeliveryInspect, _) == true` read-only, `can(Admin, OrgDelete, _) == false`). Plus `viewer_cannot_do_anything_mutating`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement as an exhaustive `match` (no wildcard arm, so adding an Action fails compilation). **Step 4:** PASS. **Step 5:** Commit `feat(api): rbac matrix`.

### Task 4: JWT auth and AuthContext extractor
**Files:** Create `apps/api/src/auth.rs`, `tests/auth.rs`; Modify `main.rs`
**Interfaces:**
- Consumes: `ApiError`, `AppState`, `Role`.
- Produces: `pub struct JwtConfig { jwks: Arc<RwLock<JwkSet>>, audience: String }`; `pub struct AuthContext { pub user_id: Uuid, pub org_id: Uuid, pub role: Role }` implementing `FromRequestParts`; org selected by path param `:org_id`, role looked up in `organization_members`. Non-member → `ApiError::NotFound` (tenant isolation, spec 7).
- [ ] **Step 1: Failing tests** (tokens signed in-test with a generated RSA key, JWKS injected into state): `valid_token_member_ok`, `missing_header_401`, `expired_token_401`, `wrong_audience_401`, `alg_none_401`, `non_member_gets_404`, `user_in_no_org_listing_orgs_returns_empty_not_500`.
- [ ] **Step 2:** FAIL. **Step 3:** Validate with `jsonwebtoken` pinned to RS256/ES256 allowlist, `aud` and `exp` required; JWKS fetched at startup and refreshed on unknown `kid` (max once/min). **Step 4:** PASS. **Step 5:** Commit `feat(api): jwt auth and tenant-scoped context`.

### Task 5: Organizations and members endpoints
**Files:** Create `src/routes/orgs.rs`, `src/routes/members.rs`, `tests/orgs.rs`, `tests/members.rs`
**Interfaces:** Produces `POST /api/v1/orgs` (creator becomes owner, body `{name, slug}`), `GET /api/v1/orgs` (caller's orgs, cursor-paginated), `GET /api/v1/orgs/:org_id/members`, `PATCH /api/v1/orgs/:org_id/members/:user_id` `{role}`, `DELETE .../members/:user_id`, `DELETE /api/v1/orgs/:org_id` (owner only). Consumes `AuthContext`, `can(.., MemberManage|OrgDelete, ..)`.
- [ ] **Step 1: Failing tests:** `create_org_makes_caller_owner`; `duplicate_slug_409_problem_json`; `invalid_slug_400`; `viewer_cannot_change_roles_403`; `admin_cannot_change_owner_role_403` (spec: manage members "except Owner"); `last_owner_demotion_409`; `concurrent_demotion_of_two_owners_one_succeeds` (two tasks via `tokio::join!`); `malformed_uuid_path_400`; `list_orgs_paginates_with_cursor`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement; map the trigger's SQLSTATE to `ApiError::Conflict`; slug validated `^[a-z0-9-]{3,40}$`. **Step 4:** PASS. **Step 5:** Commit `feat(api): orgs and members endpoints`.

### Task 6: Row Level Security as second barrier
**Files:** Create `migrations/0003_rls.sql`, `migrations/0002_api_keys.sql`, `tests/rls.rs`
**Interfaces:** Produces `api_keys` table (spec 5.1) and RLS policies on `organization_members` and `api_keys` keyed on `current_setting('app.org_id')::uuid`; a helper `db::with_org(&PgPool, Uuid) -> Transaction` that runs `SET LOCAL app.org_id`. App connects as a non-superuser role subject to RLS.
- [ ] **Step 1: Failing tests:** `query_without_org_setting_returns_no_rows`; `org_a_context_cannot_select_org_b_rows_even_with_unfiltered_query`.
- [ ] **Step 2:** FAIL. **Step 3:** Write policies; switch member queries from Task 5 to `with_org`. **Step 4:** Whole suite PASS. **Step 5:** Commit `feat(db): rls policies and api_keys table`.

### Task 7: Web shell
**Files:** Create `apps/web/` via Vite React-TS template, `apps/web/src/App.tsx` showing "RelayPulse", `README.md` run instructions.
- [ ] **Step 1:** Scaffold; add Vitest test `renders_app_name`. **Step 2:** FAIL then implement. **Step 3:** `npm run build && npm test` → PASS. **Step 4:** Commit `chore(web): react shell`.

## Self-Review
- Spec coverage: roles/matrix (2.3, Task 3), hierarchy and members (2.2, 5.1, Tasks 2/5), auth (2.4, Task 4; API-key auth itself is Plan 6), IDOR/RLS (7, Tasks 4/6), last-owner (7, Tasks 2/5), RFC 7807 and pagination (6, Tasks 1/5). Monitors, incidents, webhooks, audit are later plans by design.
- Types: `Role`, `Env`, `Action`, `AuthContext`, `ApiError`, `AppState` are defined once and reused.
