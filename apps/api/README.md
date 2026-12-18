# relaypulse-api

Rust (axum + sqlx + Postgres 16) API. Tenant isolation is enforced twice: explicit
`organization_id` filters in handlers and Row Level Security (see `migrations/0003_rls.sql`).

## Environment variables

| Variable | Required | Default | Meaning |
|---|---|---|---|
| `DATABASE_URL` | yes | | Postgres connection string of the application's login role |
| `JWT_JWKS_URL` | yes | | HTTPS URL of the identity provider's JWKS (fetched at startup, on unknown `kid`, and periodically) |
| `JWT_AUDIENCE` | yes | | Expected `aud` claim |
| `BIND_ADDR` | no | `0.0.0.0:8080` | Listen address |
| `JWKS_REFRESH_SECS` | no | `600` | Background JWKS refresh interval in seconds (minimum 60) |
| `RUST_LOG` | no | `info` | Log filter |

## Database

Start a local Postgres (port 5433, user/password/db `relaypulse`):

```sh
docker compose up -d postgres        # from the repository root
export DATABASE_URL=postgres://relaypulse:relaypulse@localhost:5433/relaypulse
```

Run the migrations (the app never runs them itself):

```sh
cd apps/api
sqlx migrate run --source ../../migrations     # needs sqlx-cli
# or, without sqlx-cli:
for f in ../../migrations/*.sql; do psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f "$f"; done
```

### Login role must be a member of `relaypulse_app`

Every tenant query runs as the NOLOGIN role `relaypulse_app` (`SET LOCAL ROLE`, see
`db::with_org`) so RLS applies even if the pool connects as a privileged user.
Migration 0003 creates that role and grants membership **only to the role that ran the
migration**. If the application connects as a different login role (the normal case in
production), grant membership explicitly:

```sh
psql "$MIGRATOR_URL" -c 'GRANT relaypulse_app TO <app_login_role>;'
```

At startup the API runs a self-check (`SET LOCAL ROLE relaypulse_app; SELECT ... FROM
organization_members`) and exits with status 1 and a clear message if the database is not
migrated or the membership is missing. `/healthz` is liveness only and does not touch the database.

Later migrations that add tables must `GRANT` privileges on them to `relaypulse_app` explicitly.

## Running

```sh
JWT_JWKS_URL=https://idp.example/.well-known/jwks.json JWT_AUDIENCE=relaypulse cargo run -p relaypulse-api
```

## Tests

Tests use `sqlx::test`, which creates throwaway databases, so `DATABASE_URL` must point at a
Postgres where the role is a superuser (the local docker-compose database is):

```sh
export DATABASE_URL=postgres://relaypulse:relaypulse@localhost:5433/relaypulse
cargo test --workspace
cargo clippy --workspace --all-targets
```
