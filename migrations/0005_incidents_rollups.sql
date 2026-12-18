-- Incidents, incident timeline updates, 90-day daily rollups (spec 5.1, 5.2),
-- and the read-only relaypulse_public role for the unauthenticated Status Page.

CREATE TABLE incidents (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    monitor_id uuid NOT NULL REFERENCES monitors (id) ON DELETE CASCADE,
    status text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'acknowledged', 'resolved')),
    severity text NOT NULL DEFAULT 'major' CHECK (severity IN ('minor', 'major', 'critical')),
    opened_at timestamptz NOT NULL DEFAULT now(),
    acknowledged_at timestamptz,
    acknowledged_by uuid,
    resolved_at timestamptz,
    mttr_seconds integer CHECK (mttr_seconds >= 0),
    root_cause text
);

CREATE TABLE incident_updates (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    incident_id uuid NOT NULL REFERENCES incidents (id) ON DELETE CASCADE,
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    author_id uuid,
    message text NOT NULL CHECK (char_length(message) BETWEEN 1 AND 2000),
    is_public boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE monitor_daily_rollups (
    monitor_id uuid NOT NULL REFERENCES monitors (id) ON DELETE CASCADE,
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    day date NOT NULL,
    total_checks integer NOT NULL DEFAULT 0 CHECK (total_checks >= 0),
    successful_checks integer NOT NULL DEFAULT 0 CHECK (successful_checks >= 0 AND successful_checks <= total_checks),
    avg_latency_ms integer CHECK (avg_latency_ms >= 0),
    p95_latency_ms integer CHECK (p95_latency_ms >= 0),
    downtime_seconds integer NOT NULL DEFAULT 0 CHECK (downtime_seconds >= 0),
    PRIMARY KEY (monitor_id, day)
);

-- At most one unresolved incident per monitor (spec 5.2).
CREATE UNIQUE INDEX uq_one_open_incident_per_monitor
    ON incidents (monitor_id)
    WHERE status IN ('open', 'acknowledged');

CREATE INDEX idx_incidents_org_opened
    ON incidents (organization_id, opened_at DESC);

CREATE INDEX idx_incident_updates_incident
    ON incident_updates (incident_id, created_at ASC);

-- Public read-only role: RLS enforces status_page_enabled and is_public flags.
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'relaypulse_public') THEN
        CREATE ROLE relaypulse_public NOLOGIN NOSUPERUSER NOBYPASSRLS;
    END IF;
END
$$;

DO $$
BEGIN
    IF current_user <> 'relaypulse_public' THEN
        EXECUTE format('GRANT relaypulse_public TO %I', current_user);
    END IF;
END
$$;

GRANT USAGE ON SCHEMA public TO relaypulse_public;
GRANT SELECT ON organizations, monitors, incidents, incident_updates, monitor_daily_rollups TO relaypulse_public;

-- App role privileges.
GRANT SELECT, INSERT, UPDATE ON incidents TO relaypulse_app;
GRANT SELECT, INSERT ON incident_updates TO relaypulse_app;
GRANT SELECT ON monitor_daily_rollups TO relaypulse_app;

-- Worker role privileges.
GRANT SELECT, INSERT, UPDATE ON incidents TO relaypulse_worker;
GRANT SELECT, INSERT, UPDATE ON monitor_daily_rollups TO relaypulse_worker;
GRANT DELETE ON check_results TO relaypulse_worker;

-- Enable and force RLS on all new tables.
ALTER TABLE incidents ENABLE ROW LEVEL SECURITY;
ALTER TABLE incidents FORCE ROW LEVEL SECURITY;
ALTER TABLE incident_updates ENABLE ROW LEVEL SECURITY;
ALTER TABLE incident_updates FORCE ROW LEVEL SECURITY;
ALTER TABLE monitor_daily_rollups ENABLE ROW LEVEL SECURITY;
ALTER TABLE monitor_daily_rollups FORCE ROW LEVEL SECURITY;

-- App policies: strictly tenant-scoped via app.org_id.
CREATE POLICY incidents_app_select ON incidents FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY incidents_app_insert ON incidents FOR INSERT TO relaypulse_app
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY incidents_app_update ON incidents FOR UPDATE TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid)
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

CREATE POLICY incident_updates_app_select ON incident_updates FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY incident_updates_app_insert ON incident_updates FOR INSERT TO relaypulse_app
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

CREATE POLICY monitor_daily_rollups_app_select ON monitor_daily_rollups FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

-- Worker policies: cross-tenant for incident lifecycle, rollups, and check retention purge.
CREATE POLICY incidents_worker_select ON incidents FOR SELECT TO relaypulse_worker
    USING (true);
CREATE POLICY incidents_worker_insert ON incidents FOR INSERT TO relaypulse_worker
    WITH CHECK (true);
CREATE POLICY incidents_worker_update ON incidents FOR UPDATE TO relaypulse_worker
    USING (true)
    WITH CHECK (true);

CREATE POLICY monitor_daily_rollups_worker_select ON monitor_daily_rollups FOR SELECT TO relaypulse_worker
    USING (true);
CREATE POLICY monitor_daily_rollups_worker_insert ON monitor_daily_rollups FOR INSERT TO relaypulse_worker
    WITH CHECK (true);
CREATE POLICY monitor_daily_rollups_worker_update ON monitor_daily_rollups FOR UPDATE TO relaypulse_worker
    USING (true)
    WITH CHECK (true);

CREATE POLICY check_results_worker_delete ON check_results FOR DELETE TO relaypulse_worker
    USING (true);

-- Public policies: only status_page_enabled orgs, is_public monitors, and is_public updates.
CREATE POLICY organizations_public_select ON organizations FOR SELECT TO relaypulse_public
    USING (status_page_enabled = true);

CREATE POLICY monitors_public_select ON monitors FOR SELECT TO relaypulse_public
    USING (
        is_public = true
        AND EXISTS (
            SELECT 1 FROM organizations o
            WHERE o.id = monitors.organization_id
              AND o.status_page_enabled = true
        )
    );

CREATE POLICY incidents_public_select ON incidents FOR SELECT TO relaypulse_public
    USING (
        EXISTS (
            SELECT 1 FROM monitors m
            JOIN organizations o ON o.id = m.organization_id
            WHERE m.id = incidents.monitor_id
              AND m.is_public = true
              AND o.status_page_enabled = true
        )
    );

CREATE POLICY incident_updates_public_select ON incident_updates FOR SELECT TO relaypulse_public
    USING (
        is_public = true
        AND EXISTS (
            SELECT 1 FROM incidents i
            JOIN monitors m ON m.id = i.monitor_id
            JOIN organizations o ON o.id = m.organization_id
            WHERE i.id = incident_updates.incident_id
              AND m.is_public = true
              AND o.status_page_enabled = true
        )
    );

CREATE POLICY monitor_daily_rollups_public_select ON monitor_daily_rollups FOR SELECT TO relaypulse_public
    USING (
        EXISTS (
            SELECT 1 FROM monitors m
            JOIN organizations o ON o.id = m.organization_id
            WHERE m.id = monitor_daily_rollups.monitor_id
              AND m.is_public = true
              AND o.status_page_enabled = true
        )
    );
