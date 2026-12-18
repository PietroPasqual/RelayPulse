-- Row Level Security: the second tenant-isolation barrier. Handlers still filter
-- by organization_id explicitly; these policies make a forgotten filter harmless.
--
-- The application runs its queries as the NOLOGIN role relaypulse_app (see
-- db::with_org: SET LOCAL ROLE + set_config('app.org_id' / 'app.user_id')).
-- Superusers and BYPASSRLS roles skip RLS, hence the dedicated role, and FORCE
-- so that even a (non-superuser) table owner is subject to the policies.
-- With no context set, nullif(...,'')::uuid is NULL, comparisons are NULL, and
-- no row is visible or writable (fail closed).

DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'relaypulse_app') THEN
        CREATE ROLE relaypulse_app NOLOGIN NOSUPERUSER NOBYPASSRLS;
    END IF;
END
$$;

-- SET ROLE requires membership; lets the connecting role (the migrator / app
-- login role) switch to relaypulse_app. Harmless if it is already a superuser.
DO $$
BEGIN
    IF current_user <> 'relaypulse_app' THEN
        EXECUTE format('GRANT relaypulse_app TO %I', current_user);
    END IF;
END
$$;

GRANT USAGE ON SCHEMA public TO relaypulse_app;
-- No TRUNCATE (it is not subject to RLS), no DDL. No sequences exist yet.
-- Later migrations adding tables must grant to relaypulse_app explicitly.
GRANT SELECT, INSERT, UPDATE, DELETE ON organizations, organization_members, api_keys TO relaypulse_app;

ALTER TABLE organization_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE organization_members FORCE ROW LEVEL SECURITY;
ALTER TABLE api_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE api_keys FORCE ROW LEVEL SECURITY;
ALTER TABLE organizations ENABLE ROW LEVEL SECURITY;
ALTER TABLE organizations FORCE ROW LEVEL SECURITY;

-- Every policy is scoped TO relaypulse_app: other non-bypass roles (e.g. Supabase
-- anon/authenticated, which receive default privileges on public tables) get
-- default-deny instead of picking up e.g. the unrestricted organizations INSERT.

-- organization_members -------------------------------------------------------
-- SELECT: rows of the current org, or the caller's own rows (the user_id arm
-- lets the membership lookup and "list my orgs" work before an org is chosen).
-- Judgment call: the user_id arm is SELECT-only. If it also applied to
-- INSERT/UPDATE/DELETE, a caller could add themselves to any org. All writes
-- require the row to belong to app.org_id. Creating an org therefore sets
-- app.org_id to the new org's id (generated in the application) before
-- inserting the first owner row.
CREATE POLICY members_select ON organization_members FOR SELECT TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid
        OR user_id = nullif(current_setting('app.user_id', true), '')::uuid);
CREATE POLICY members_insert ON organization_members FOR INSERT TO relaypulse_app
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY members_update ON organization_members FOR UPDATE TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid)
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY members_delete ON organization_members FOR DELETE TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

-- api_keys -------------------------------------------------------------------
CREATE POLICY api_keys_org ON api_keys FOR ALL TO relaypulse_app
    USING (organization_id = nullif(current_setting('app.org_id', true), '')::uuid)
    WITH CHECK (organization_id = nullif(current_setting('app.org_id', true), '')::uuid);

-- organizations --------------------------------------------------------------
-- Visible / modifiable only if the caller can see a membership row for it
-- (the subselect is itself filtered by the members policy above).
-- INSERT is unrestricted: an org exists before any membership does. Note that an
-- INSERT ... RETURNING would fail the SELECT policy for the not-yet-visible row,
-- so creation inserts without RETURNING, adds the owner membership in the same
-- transaction, then reads the org back.
CREATE POLICY organizations_select ON organizations FOR SELECT TO relaypulse_app
    USING (EXISTS (SELECT 1 FROM organization_members m WHERE m.organization_id = organizations.id));
CREATE POLICY organizations_insert ON organizations FOR INSERT TO relaypulse_app
    WITH CHECK (true);
-- Writes are keyed on app.org_id (mandatory): the membership arm alone would let a
-- caller with memberships in several orgs modify/delete ALL of them from a
-- request scoped to one, because members_select exposes their own rows everywhere.
CREATE POLICY organizations_update ON organizations FOR UPDATE TO relaypulse_app
    USING (id = nullif(current_setting('app.org_id', true), '')::uuid
           AND EXISTS (SELECT 1 FROM organization_members m WHERE m.organization_id = organizations.id))
    WITH CHECK (id = nullif(current_setting('app.org_id', true), '')::uuid);
CREATE POLICY organizations_delete ON organizations FOR DELETE TO relaypulse_app
    USING (id = nullif(current_setting('app.org_id', true), '')::uuid
           AND EXISTS (SELECT 1 FROM organization_members m WHERE m.organization_id = organizations.id));
