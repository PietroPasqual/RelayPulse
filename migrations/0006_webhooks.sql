-- Webhook endpoints, immutable events, transactional delivery queue, and attempt logs (spec 5.1, 5.2).

CREATE TABLE webhook_endpoints (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    environment text NOT NULL CHECK (environment IN ('production', 'staging', 'development')),
    url text NOT NULL,
    subscribed_events text[] NOT NULL DEFAULT '{}',
    secret_encrypted bytea NOT NULL,
    previous_secret_encrypted bytea,
    secret_grace_until timestamptz,
    status text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'auto_disabled')),
    consecutive_dlq_count integer NOT NULL DEFAULT 0 CHECK (consecutive_dlq_count >= 0),
    last_dlq_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE webhook_events (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    environment text NOT NULL CHECK (environment IN ('production', 'staging', 'development')),
    type text NOT NULL,
    payload jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE webhook_deliveries (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    event_id uuid NOT NULL REFERENCES webhook_events (id) ON DELETE CASCADE,
    endpoint_id uuid NOT NULL REFERENCES webhook_endpoints (id) ON DELETE CASCADE,
    status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'processing', 'retrying', 'delivered', 'dead_letter')),
    attempt_count integer NOT NULL DEFAULT 0 CHECK (attempt_count >= 0),
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    locked_until timestamptz,
    last_http_status integer,
    last_latency_ms integer,
    is_replay boolean NOT NULL DEFAULT false,
    replayed_from_id uuid REFERENCES webhook_deliveries (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE webhook_delivery_attempts (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    delivery_id uuid NOT NULL REFERENCES webhook_deliveries (id) ON DELETE CASCADE,
    attempt_number integer NOT NULL CHECK (attempt_number >= 1),
    request_headers jsonb NOT NULL DEFAULT '{}',
    response_status integer,
    response_headers jsonb,
    response_body_preview text,
    latency_ms integer,
    error_reason text,
    attempted_at timestamptz NOT NULL DEFAULT now()
);

-- Queue claim: quickly locate pending/retrying deliveries ready for dispatch (spec 5.2).
CREATE INDEX idx_webhook_deliveries_queue
    ON webhook_deliveries (next_attempt_at)
    WHERE status IN ('pending', 'retrying');

-- Lease sweeper: locate processing deliveries with expired locks.
CREATE INDEX idx_webhook_deliveries_locked
    ON webhook_deliveries (locked_until)
    WHERE status = 'processing';

-- Delivery inspector listing by organization.
CREATE INDEX idx_webhook_deliveries_org_time
    ON webhook_deliveries (organization_id, created_at DESC);

-- Attempt timeline per delivery.
CREATE INDEX idx_webhook_attempts_delivery
    ON webhook_delivery_attempts (delivery_id, attempt_number ASC);

-- App role privileges.
GRANT SELECT, INSERT, UPDATE, DELETE ON webhook_endpoints TO relaypulse_app;
GRANT SELECT, INSERT ON webhook_events TO relaypulse_app;
GRANT SELECT, INSERT ON webhook_deliveries TO relaypulse_app;
GRANT SELECT ON webhook_delivery_attempts TO relaypulse_app;

-- Worker role privileges.
GRANT SELECT, UPDATE ON webhook_endpoints TO relaypulse_worker;
GRANT SELECT, INSERT ON webhook_events TO relaypulse_worker;
GRANT SELECT, INSERT, UPDATE ON webhook_deliveries TO relaypulse_worker;
GRANT SELECT, INSERT ON webhook_delivery_attempts TO relaypulse_worker;
GRANT USAGE ON SEQUENCE webhook_delivery_attempts_id_seq TO relaypulse_worker;

-- Enable and force RLS on all webhook tables.
ALTER TABLE webhook_endpoints ENABLE ROW LEVEL SECURITY;
ALTER TABLE webhook_endpoints FORCE ROW LEVEL SECURITY;
ALTER TABLE webhook_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE webhook_events FORCE ROW LEVEL SECURITY;
ALTER TABLE webhook_deliveries ENABLE ROW LEVEL SECURITY;
ALTER TABLE webhook_deliveries FORCE ROW LEVEL SECURITY;
ALTER TABLE webhook_delivery_attempts ENABLE ROW LEVEL SECURITY;
ALTER TABLE webhook_delivery_attempts FORCE ROW LEVEL SECURITY;

-- App policies: strictly tenant-scoped via app.org_id.
CREATE POLICY webhook_endpoints_app_org ON webhook_endpoints FOR ALL TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid)
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

CREATE POLICY webhook_events_app_select ON webhook_events FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY webhook_events_app_insert ON webhook_events FOR INSERT TO relaypulse_app
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

CREATE POLICY webhook_deliveries_app_select ON webhook_deliveries FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY webhook_deliveries_app_insert ON webhook_deliveries FOR INSERT TO relaypulse_app
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

CREATE POLICY webhook_delivery_attempts_app_select ON webhook_delivery_attempts FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

-- Worker policies: cross-tenant queue processing, event emission, and attempt logging.
CREATE POLICY webhook_endpoints_worker_select ON webhook_endpoints FOR SELECT TO relaypulse_worker
    USING (true);
CREATE POLICY webhook_endpoints_worker_update ON webhook_endpoints FOR UPDATE TO relaypulse_worker
    USING (true)
    WITH CHECK (true);

CREATE POLICY webhook_events_worker_select ON webhook_events FOR SELECT TO relaypulse_worker
    USING (true);
CREATE POLICY webhook_events_worker_insert ON webhook_events FOR INSERT TO relaypulse_worker
    WITH CHECK (true);

CREATE POLICY webhook_deliveries_worker_select ON webhook_deliveries FOR SELECT TO relaypulse_worker
    USING (true);
CREATE POLICY webhook_deliveries_worker_insert ON webhook_deliveries FOR INSERT TO relaypulse_worker
    WITH CHECK (true);
CREATE POLICY webhook_deliveries_worker_update ON webhook_deliveries FOR UPDATE TO relaypulse_worker
    USING (true)
    WITH CHECK (true);

CREATE POLICY webhook_delivery_attempts_worker_select ON webhook_delivery_attempts FOR SELECT TO relaypulse_worker
    USING (true);
CREATE POLICY webhook_delivery_attempts_worker_insert ON webhook_delivery_attempts FOR INSERT TO relaypulse_worker
    WITH CHECK (true);
