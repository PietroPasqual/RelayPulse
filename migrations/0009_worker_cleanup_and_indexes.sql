-- 1) Permissions and RLS policies for relaypulse_worker retention purges in rollups.rs
GRANT SELECT, DELETE ON idempotency_keys TO relaypulse_worker;
GRANT DELETE ON webhook_deliveries, webhook_delivery_attempts, webhook_events TO relaypulse_worker;

CREATE POLICY idempotency_keys_worker_select
    ON idempotency_keys FOR SELECT TO relaypulse_worker
    USING (true);

CREATE POLICY idempotency_keys_worker_delete
    ON idempotency_keys FOR DELETE TO relaypulse_worker
    USING (true);

CREATE POLICY webhook_deliveries_worker_delete
    ON webhook_deliveries FOR DELETE TO relaypulse_worker
    USING (true);

CREATE POLICY webhook_delivery_attempts_worker_delete
    ON webhook_delivery_attempts FOR DELETE TO relaypulse_worker
    USING (true);

CREATE POLICY webhook_events_worker_delete
    ON webhook_events FOR DELETE TO relaypulse_worker
    USING (true);

-- 2) Missing indexes for purges, event FK lookups, and user/org queries
CREATE INDEX IF NOT EXISTS idx_idempotency_keys_expires
    ON idempotency_keys (expires_at);

CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_event
    ON webhook_deliveries (event_id);

CREATE INDEX IF NOT EXISTS idx_webhook_events_created
    ON webhook_events (created_at);

CREATE INDEX IF NOT EXISTS idx_check_results_checked_at
    ON check_results (checked_at);

CREATE INDEX IF NOT EXISTS idx_org_members_user
    ON organization_members (user_id);
