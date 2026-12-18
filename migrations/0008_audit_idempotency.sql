-- Append-only audit logs and request idempotency keys (spec 5.1, 5.2).

CREATE TABLE audit_logs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    actor_id uuid,
    actor_type text NOT NULL CHECK (actor_type IN ('user', 'api_key')),
    action text NOT NULL,
    resource_type text NOT NULL,
    resource_id text NOT NULL,
    ip_address text,
    before_state jsonb,
    after_state jsonb,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_audit_logs_org_time ON audit_logs (organization_id, created_at DESC);

CREATE TABLE idempotency_keys (
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    key text NOT NULL,
    request_hash text NOT NULL,
    response_status integer NOT NULL,
    response_body jsonb NOT NULL,
    expires_at timestamptz NOT NULL DEFAULT now() + interval '24 hours',
    PRIMARY KEY (organization_id, key)
);

-- App role privileges:
-- audit_logs is strictly append-only (SELECT, INSERT only; NO UPDATE or DELETE).
GRANT SELECT, INSERT ON audit_logs TO relaypulse_app;
GRANT USAGE ON SEQUENCE audit_logs_id_seq TO relaypulse_app;

-- idempotency_keys allows DELETE so expired entries can be overwritten.
GRANT SELECT, INSERT, DELETE ON idempotency_keys TO relaypulse_app;

-- Worker role privileges on api_keys for Bearer rp_live_... auth lookup before app.org_id is known.
GRANT SELECT, UPDATE ON api_keys TO relaypulse_worker;

-- Enable and force RLS on audit_logs and idempotency_keys.
ALTER TABLE audit_logs ENABLE ROW LEVEL SECURITY;
ALTER TABLE audit_logs FORCE ROW LEVEL SECURITY;
ALTER TABLE idempotency_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE idempotency_keys FORCE ROW LEVEL SECURITY;

-- App policies: strictly tenant-scoped via app.org_id.
CREATE POLICY audit_logs_app_select ON audit_logs FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY audit_logs_app_insert ON audit_logs FOR INSERT TO relaypulse_app
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

CREATE POLICY idempotency_keys_app_select ON idempotency_keys FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY idempotency_keys_app_insert ON idempotency_keys FOR INSERT TO relaypulse_app
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY idempotency_keys_app_delete ON idempotency_keys FOR DELETE TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

-- Worker policies on api_keys: cross-tenant lookup by key_hash and last_used_at update.
CREATE POLICY api_keys_worker_select ON api_keys FOR SELECT TO relaypulse_worker
    USING (true);
CREATE POLICY api_keys_worker_update ON api_keys FOR UPDATE TO relaypulse_worker
    USING (true)
    WITH CHECK (true);
