# RelayPulse

Multi-tenant uptime monitoring and check execution API (Rust, axum, sqlx, Postgres 16).

## Environment variables

| Variable | Required | Default | Meaning |
|---|---|---|---|
| `DATABASE_URL` | yes | | Postgres connection string of the application's login role |
| `BIND_ADDR` | no | `0.0.0.0:8080` | HTTP server listen address (falls back to `0.0.0.0:$PORT` if unset) |
| `PORT` | no | `8080` | Listen port fallback when `BIND_ADDR` is unset (used by Fly.io/Render/Railway) |
| `AUTO_MIGRATE` | no | `false` | Run embedded SQL migrations at startup before `self_check` (`true`/`1`) |
| `JWT_AUDIENCE` | yes | | Expected `aud` claim on bearer JWTs |
| `JWT_JWKS_URL` | yes | | HTTPS URL of the identity provider's JWKS |
| `MONITOR_HEADERS_KEY` | yes | | Base64-encoded 32-byte AES-256-GCM key for encrypting monitor custom headers at rest |
| `SCHEDULER_ENABLED` | no | `true` | Enable (`true`/`1`) or disable the in-process check scheduler |
| `SCHEDULER_TICK_SECS` | no | `10` | Scheduler tick interval in seconds (minimum 1) |
| `CHECK_CONCURRENCY` | no | `50` | Maximum concurrent in-flight monitor checks (minimum 1) |
| `WEBHOOK_TICK_SECS` | no | `5` | Webhook worker tick interval in seconds (minimum 1) |
| `WEBHOOK_CONCURRENCY` | no | `20` | Maximum concurrent in-flight webhook deliveries (minimum 1) |
| `ALLOW_PRIVATE_TARGETS` | no | `false` | Permit private/loopback SSRF targets when `true`/`1` (dev/testing only) |
| `JWKS_REFRESH_SECS` | no | `600` | Background JWKS refresh interval in seconds (minimum 60) |
| `ROLLUP_INTERVAL_SECS` | no | `3600` | Daily rollup aggregation and 30-day check retention purge interval in seconds (minimum 1) |
| `CORS_ORIGIN` | no | `*` | Allowed CORS origin(s), comma-separated (defaults to permissive `*` when unset) |
| `RUST_LOG` | no | `info` | `tracing` log filter |

## Database setup

Start Postgres and run migrations:

```sh
docker compose up -d postgres
export DATABASE_URL=postgres://relaypulse:relaypulse@localhost:5433/relaypulse
sqlx migrate run --source migrations
```

### Role grants

Tenant-scoped queries run under `relaypulse_app` (subject to Row Level Security), background scheduler queries run under `relaypulse_worker` (cross-tenant), and unauthenticated public status page queries run under `relaypulse_public` (read-only, RLS-filtered to enabled status pages and public monitors/updates). If the application connects as a login role different from the migrator role, grant all three roles explicitly:

```sh
psql "$MIGRATOR_URL" -c 'GRANT relaypulse_app TO <login>;'
psql "$MIGRATOR_URL" -c 'GRANT relaypulse_worker TO <login>;'
psql "$MIGRATOR_URL" -c 'GRANT relaypulse_public TO <login>;'
```

At startup, `db::self_check` verifies that migrations are applied and that the login role can `SET LOCAL ROLE` to `relaypulse_app`, `relaypulse_worker`, and `relaypulse_public`.

## Tests

```sh
export DATABASE_URL=postgres://relaypulse:relaypulse@localhost:5433/relaypulse
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```
