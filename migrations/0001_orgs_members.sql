CREATE TABLE organizations (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL,
    slug text NOT NULL UNIQUE,
    status_page_enabled boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE organization_members (
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    user_id uuid NOT NULL,
    role text NOT NULL CHECK (role IN ('owner', 'admin', 'developer', 'viewer')),
    invited_by uuid,
    PRIMARY KEY (organization_id, user_id)
);

-- Guarantees every organization keeps at least one owner.
-- Locks all owner rows of the org (in a fixed order, to avoid deadlocks) before
-- counting, so concurrent demotions/removals serialize; the loser re-evaluates
-- against committed state and is rejected with 'last_owner_required' (P0001).
CREATE FUNCTION enforce_min_one_owner() RETURNS trigger AS $$
DECLARE
    owner_row record;
    other_owners integer := 0;
BEGIN
    IF OLD.role <> 'owner' THEN
        RETURN CASE TG_OP WHEN 'DELETE' THEN OLD ELSE NEW END;
    END IF;

    -- Still an owner of the same org after UPDATE: nothing to enforce.
    IF TG_OP = 'UPDATE' AND NEW.role = 'owner' AND NEW.organization_id = OLD.organization_id THEN
        RETURN NEW;
    END IF;

    -- Member removed because the organization itself is being deleted (cascade).
    IF NOT EXISTS (SELECT 1 FROM organizations WHERE id = OLD.organization_id) THEN
        RETURN CASE TG_OP WHEN 'DELETE' THEN OLD ELSE NEW END;
    END IF;

    FOR owner_row IN
        SELECT user_id FROM organization_members
        WHERE organization_id = OLD.organization_id AND role = 'owner'
        ORDER BY user_id
        FOR UPDATE
    LOOP
        IF owner_row.user_id <> OLD.user_id THEN
            other_owners := other_owners + 1;
        END IF;
    END LOOP;

    IF other_owners = 0 THEN
        RAISE EXCEPTION USING ERRCODE = 'P0001', MESSAGE = 'last_owner_required';
    END IF;

    RETURN CASE TG_OP WHEN 'DELETE' THEN OLD ELSE NEW END;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER enforce_min_one_owner
    BEFORE UPDATE OR DELETE ON organization_members
    FOR EACH ROW EXECUTE FUNCTION enforce_min_one_owner();
