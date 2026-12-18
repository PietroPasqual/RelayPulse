-- Monitors and check results (spec 5.1, 5.2), plus the cross-tenant
-- relaypulse_worker role used by the background check scheduler.

CREATE TABLE monitors (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    environment text NOT NULL CHECK (environment IN ('production', 'staging', 'development')),
    name text NOT NULL,
    url text NOT NULL,
    method text NOT NULL DEFAULT 'GET' CHECK (method IN ('GET', 'HEAD', 'POST')),
    headers_encrypted bytea,
    header_names text[] NOT NULL DEFAULT '{}',
    body text,
    interval_sec integer NOT NULL CHECK (interval_sec IN (30, 60, 300, 900)),
    timeout_ms integer NOT NULL DEFAULT 10000 CHECK (timeout_ms BETWEEN 1000 AND 15000),
    expected_status_min integer NOT NULL DEFAULT 200 CHECK (expected_status_min BETWEEN 100 AND 599),
    expected_status_max integer NOT NULL DEFAULT 299 CHECK (expected_status_max BETWEEN 100 AND 599),
    expect_body_contains text,
    expect_json_pointer text,
    expect_json_value text,
    degraded_ms integer NOT NULL DEFAULT 1500 CHECK (degraded_ms >= 100 AND degraded_ms <= timeout_ms),
    degraded_threshold integer NOT NULL DEFAULT 2 CHECK (degraded_threshold BETWEEN 1 AND 10),
    failure_threshold integer NOT NULL DEFAULT 2 CHECK (failure_threshold BETWEEN 1 AND 10),
    recovery_threshold integer NOT NULL DEFAULT 2 CHECK (recovery_threshold BETWEEN 1 AND 10),
    status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'up', 'degraded', 'down', 'paused')),
    consecutive_failures integer NOT NULL DEFAULT 0 CHECK (consecutive_failures >= 0),
    consecutive_successes integer NOT NULL DEFAULT 0 CHECK (consecutive_successes >= 0),
    consecutive_degraded integer NOT NULL DEFAULT 0 CHECK (consecutive_degraded >= 0),
    next_check_at timestamptz NOT NULL DEFAULT now(),
    last_checked_at timestamptz,
    is_public boolean NOT NULL DEFAULT false,
    created_by uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (expected_status_min <= expected_status_max)
);

CREATE TABLE check_results (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    monitor_id uuid NOT NULL REFERENCES monitors (id) ON DELETE CASCADE,
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    checked_at timestamptz NOT NULL DEFAULT now(),
    status text NOT NULL CHECK (status IN ('up', 'degraded', 'fail', 'blocked_ssrf')),
    http_status integer,
    latency_ms integer,
    dns_ms integer,
    tls_ms integer,
    ttfb_ms integer,
    error_code text,
    error_message text
);

-- Scheduler: quickly locate due monitors that are not paused (spec 5.2).
CREATE INDEX idx_monitors_due
    ON monitors (next_check_at)
    WHERE status <> 'paused';

-- Recent check history per monitor (spec 5.2).
CREATE INDEX idx_check_results_monitor_time
    ON check_results (monitor_id, checked_at DESC);

-- Worker role: cross-tenant by design for claiming due monitors and recording checks.
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'relaypulse_worker') THEN
        CREATE ROLE relaypulse_worker NOLOGIN NOSUPERUSER NOBYPASSRLS;
    END IF;
END
$$;

DO $$
BEGIN
    IF current_user <> 'relaypulse_worker' THEN
        EXECUTE format('GRANT relaypulse_worker TO %I', current_user);
    END IF;
END
$$;

GRANT USAGE ON SCHEMA public TO relaypulse_worker;
GRANT SELECT, UPDATE ON monitors TO relaypulse_worker;
GRANT SELECT, INSERT ON check_results TO relaypulse_worker;
GRANT USAGE ON SEQUENCE check_results_id_seq TO relaypulse_worker;

GRANT SELECT, INSERT, UPDATE, DELETE ON monitors TO relaypulse_app;
GRANT SELECT ON check_results TO relaypulse_app;

ALTER TABLE monitors ENABLE ROW LEVEL SECURITY;
ALTER TABLE monitors FORCE ROW LEVEL SECURITY;
ALTER TABLE check_results ENABLE ROW LEVEL SECURITY;
ALTER TABLE check_results FORCE ROW LEVEL SECURITY;

-- App policies: strictly tenant-scoped via app.org_id.
CREATE POLICY monitors_app_org ON monitors FOR ALL TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid)
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

CREATE POLICY check_results_app_select ON check_results FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

-- Worker policies: cross-tenant read/update on monitors and read/insert on check_results.
CREATE POLICY monitors_worker_select ON monitors FOR SELECT TO relaypulse_worker
    USING (true);
CREATE POLICY monitors_worker_update ON monitors FOR UPDATE TO relaypulse_worker
    USING (true)
    WITH CHECK (true);

CREATE POLICY check_results_worker_select ON check_results FOR SELECT TO relaypulse_worker
    USING (true);
CREATE POLICY check_results_worker_insert ON check_results FOR INSERT TO relaypulse_worker
    WITH CHECK (true);
