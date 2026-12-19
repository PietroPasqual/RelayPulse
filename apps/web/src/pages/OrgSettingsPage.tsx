import { useEffect, useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Copy, ExternalLink, Plus, Trash2 } from 'lucide-react';
import { ApiClient, ApiRequestError } from '../api/client';
import type { OrgSummary, Role } from '../api/types';
import { ConfirmButton } from '../components/ConfirmButton';
import { useToast } from '../components/ToastProvider';

interface OrgSettingsPageProps {
  client: ApiClient;
  isConfigured?: boolean;
  currentOrg?: OrgSummary | null;
  currentUser?: { id: string; email?: string | null } | null;
  onOrgUpdated?: (org: OrgSummary) => void;
  onOpenStatusPage?: (slug: string) => void;
}

const ROLE_OPTIONS: Role[] = ['owner', 'admin', 'developer', 'viewer'];

function formatError(err: unknown): string {
  if (err instanceof ApiRequestError) {
    return `${err.problem.title} (${err.status}): ${err.problem.detail}`;
  }
  if (err instanceof Error) return err.message;
  return 'An unexpected error occurred.';
}

export function OrgSettingsPage({
  client,
  isConfigured = true,
  currentOrg = null,
  currentUser = null,
  onOrgUpdated,
  onOpenStatusPage,
}: OrgSettingsPageProps) {
  const queryClient = useQueryClient();
  const { pushToast } = useToast();
  const [orgName, setOrgName] = useState(currentOrg?.name ?? '');
  const [statusPageEnabled, setStatusPageEnabled] = useState(
    currentOrg?.status_page_enabled ?? true,
  );
  const [newUserId, setNewUserId] = useState('');
  const [newRole, setNewRole] = useState<Role>('viewer');
  const [infoMessage, setInfoMessage] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    setOrgName(currentOrg?.name ?? '');
    setStatusPageEnabled(currentOrg?.status_page_enabled ?? true);
  }, [currentOrg?.id, currentOrg?.name, currentOrg?.status_page_enabled]);

  const membersQuery = useQuery({
    queryKey: ['members'],
    queryFn: () => client.getMembers({ limit: 100 }),
    enabled: isConfigured,
  });

  const patchOrgMutation = useMutation({
    mutationFn: () =>
      client.patchOrg({
        name: orgName.trim() || undefined,
        status_page_enabled: statusPageEnabled,
      }),
    onSuccess: (updated) => {
      setActionError(null);
      setInfoMessage('Organization settings saved.');
      pushToast('Organization settings saved', 'success');
      onOrgUpdated?.(updated);
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const addMemberMutation = useMutation({
    mutationFn: () => client.addMember({ user_id: newUserId.trim(), role: newRole }),
    onSuccess: () => {
      setActionError(null);
      setInfoMessage('Member added.');
      pushToast('Member added', 'success');
      setNewUserId('');
      void queryClient.invalidateQueries({ queryKey: ['members'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const patchRoleMutation = useMutation({
    mutationFn: ({ userId, role }: { userId: string; role: Role }) =>
      client.patchMemberRole(userId, role),
    onSuccess: () => {
      setActionError(null);
      setInfoMessage('Member role updated.');
      pushToast('Member role updated', 'success');
      void queryClient.invalidateQueries({ queryKey: ['members'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const removeMemberMutation = useMutation({
    mutationFn: (userId: string) => client.removeMember(userId),
    onSuccess: () => {
      setActionError(null);
      setInfoMessage('Member removed.');
      pushToast('Member removed', 'success');
      void queryClient.invalidateQueries({ queryKey: ['members'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  function handleSaveOrg(e: FormEvent) {
    e.preventDefault();
    patchOrgMutation.mutate();
  }

  function handleAddMember(e: FormEvent) {
    e.preventDefault();
    if (!newUserId.trim()) return;
    addMemberMutation.mutate();
  }

  async function handleCopyUserId() {
    if (!currentUser?.id) return;
    try {
      await navigator.clipboard?.writeText(currentUser.id);
      pushToast('User ID copied to clipboard', 'success');
    } catch {
      pushToast('Could not copy User ID', 'error');
    }
  }

  const members = membersQuery.data?.items ?? [];

  return (
    <section aria-label="Organization & Members">
      <div className="page-header">
        <div>
          <h1 className="page-title">Organization &amp; Members</h1>
          <p className="page-subtitle">
            Update organization settings, public status page visibility, and member roles.
          </p>
        </div>
        {isConfigured && currentOrg?.slug && (
          <a
            href={`#/status/${encodeURIComponent(currentOrg.slug)}`}
            className="btn"
            onClick={(e) => {
              if (onOpenStatusPage) {
                e.preventDefault();
                onOpenStatusPage(currentOrg.slug);
              }
            }}
          >
            <ExternalLink size={14} />
            Open Public Status Page
          </a>
        )}
      </div>

      {currentUser && (
        <div className="card" style={{ marginBottom: 18 }}>
          <p className="card-title">Your Account</p>
          <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', justifyContent: 'space-between', gap: 10 }}>
            <div>
              {currentUser.email && <div style={{ fontWeight: 500 }}>{currentUser.email}</div>}
              <code className="mono" style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                {currentUser.id}
              </code>
            </div>
            <button type="button" className="btn btn-sm" onClick={() => void handleCopyUserId()}>
              <Copy size={13} />
              Copy User ID
            </button>
          </div>
        </div>
      )}

      {!isConfigured && (
        <div className="empty-state">
          Sign in and select an organization to manage settings and members.
        </div>
      )}

      {isConfigured && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 18 }}>
          {actionError && (
            <div className="alert-error" role="alert">
              {actionError}
            </div>
          )}

          {infoMessage && (
            <div className="banner-info" role="status">
              {infoMessage}
            </div>
          )}

          <form className="card" onSubmit={handleSaveOrg} aria-label="Organization Settings Form">
            <p className="card-title">Organization Settings</p>
            <div className="form-grid">
              <div className="field" style={{ gridColumn: 'span 2' }}>
                <label htmlFor="org-settings-name">Organization Name</label>
                <input
                  id="org-settings-name"
                  className="input"
                  type="text"
                  value={orgName}
                  onChange={(e) => setOrgName(e.target.value)}
                  maxLength={100}
                  required
                />
              </div>
              <div className="field" style={{ justifyContent: 'flex-end' }}>
                <label className="checkbox-row">
                  <input
                    type="checkbox"
                    checked={statusPageEnabled}
                    onChange={(e) => setStatusPageEnabled(e.target.checked)}
                  />
                  <span>Public status page enabled</span>
                </label>
              </div>
            </div>

            <div style={{ marginTop: 14, display: 'flex', justifyContent: 'flex-end' }}>
              <button
                type="submit"
                className="btn btn-primary"
                disabled={patchOrgMutation.isPending || !orgName.trim()}
              >
                {patchOrgMutation.isPending ? 'Saving…' : 'Save Settings'}
              </button>
            </div>
          </form>

          <form className="card" onSubmit={handleAddMember} aria-label="Add Member Form">
            <p className="card-title">Add Member</p>
            <div className="form-grid">
              <div className="field" style={{ gridColumn: 'span 2' }}>
                <label htmlFor="member-user-id">User ID (UUID)</label>
                <input
                  id="member-user-id"
                  className="input"
                  type="text"
                  placeholder="00000000-0000-0000-0000-000000000000"
                  value={newUserId}
                  onChange={(e) => setNewUserId(e.target.value)}
                  required
                />
              </div>
              <div className="field">
                <label htmlFor="member-role">Role</label>
                <select
                  id="member-role"
                  className="select"
                  value={newRole}
                  onChange={(e) => setNewRole(e.target.value as Role)}
                >
                  {ROLE_OPTIONS.map((role) => (
                    <option key={role} value={role}>
                      {role}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            <div style={{ marginTop: 14, display: 'flex', justifyContent: 'flex-end' }}>
              <button
                type="submit"
                className="btn btn-primary"
                disabled={addMemberMutation.isPending || !newUserId.trim()}
              >
                <Plus size={14} />
                {addMemberMutation.isPending ? 'Adding…' : 'Add Member'}
              </button>
            </div>
          </form>

          <div className="card">
            <p className="card-title">Members</p>
            {membersQuery.isLoading && <div className="empty-state">Loading members…</div>}
            {membersQuery.isError && (
              <div className="alert-error">{formatError(membersQuery.error)}</div>
            )}
            {!membersQuery.isLoading && !membersQuery.isError && members.length === 0 && (
              <div className="empty-state">No members found.</div>
            )}
            {members.length > 0 && (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>User ID</th>
                      <th>Role</th>
                      <th className="hide-mobile">Invited By</th>
                      <th>Actions</th>
                    </tr>
                  </thead>
                  <tbody>
                    {members.map((m) => (
                      <tr key={m.user_id}>
                        <td>
                          <code className="mono">{m.user_id}</code>
                        </td>
                        <td>
                          <select
                            className="select"
                            aria-label={`Role for ${m.user_id}`}
                            value={m.role}
                            disabled={patchRoleMutation.isPending}
                            onChange={(e) =>
                              patchRoleMutation.mutate({
                                userId: m.user_id,
                                role: e.target.value as Role,
                              })
                            }
                          >
                            {ROLE_OPTIONS.map((role) => (
                              <option key={role} value={role}>
                                {role}
                              </option>
                            ))}
                          </select>
                        </td>
                        <td className="mono hide-mobile">{m.invited_by ?? '—'}</td>
                        <td>
                          <ConfirmButton
                            disabled={removeMemberMutation.isPending}
                            onConfirm={() => removeMemberMutation.mutate(m.user_id)}
                            ariaLabel={`Remove ${m.user_id}`}
                          >
                            <Trash2 size={12} />
                            Remove
                          </ConfirmButton>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
