import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Check, Copy, Plus, Trash2, X } from 'lucide-react';
import { ApiClient, ApiRequestError } from '../api/client';
import type { CreateApiKeyInput, Env } from '../api/types';

interface ApiKeysPageProps {
  client: ApiClient;
  isConfigured?: boolean;
}

const ENV_OPTIONS: Env[] = ['production', 'staging', 'development'];
const SCOPE_OPTIONS = [
  'monitors:read',
  'monitors:write',
  'incidents:read',
  'incidents:write',
  'webhooks:read',
  'webhooks:write',
  'audit:read',
  'admin',
] as const;

function formatError(err: unknown): string {
  if (err instanceof ApiRequestError) {
    return `${err.problem.title} (${err.status}): ${err.problem.detail}`;
  }
  if (err instanceof Error) return err.message;
  return 'An unexpected error occurred.';
}

function formatTimestamp(iso: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString();
}

export function ApiKeysPage({ client, isConfigured = true }: ApiKeysPageProps) {
  const queryClient = useQueryClient();
  const [showForm, setShowForm] = useState(false);
  const [name, setName] = useState('');
  const [environment, setEnvironment] = useState<Env>('staging');
  const [scopes, setScopes] = useState<string[]>(['monitors:read']);
  const [revealedKey, setRevealedKey] = useState<{ name: string; key: string } | null>(null);
  const [copied, setCopied] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const keysQuery = useQuery({
    queryKey: ['api-keys'],
    queryFn: () => client.getApiKeys(),
    enabled: isConfigured,
  });

  const createMutation = useMutation({
    mutationFn: (input: CreateApiKeyInput) => client.createApiKey(input),
    onSuccess: (created) => {
      setActionError(null);
      setRevealedKey({ name: created.name, key: created.key });
      setCopied(false);
      setName('');
      setShowForm(false);
      void queryClient.invalidateQueries({ queryKey: ['api-keys'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const revokeMutation = useMutation({
    mutationFn: (keyId: string) => client.revokeApiKey(keyId),
    onSuccess: () => {
      setActionError(null);
      void queryClient.invalidateQueries({ queryKey: ['api-keys'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  function toggleScope(scope: string) {
    setScopes((prev) =>
      prev.includes(scope) ? prev.filter((s) => s !== scope) : [...prev, scope],
    );
  }

  function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (!name.trim()) return;
    createMutation.mutate({ name: name.trim(), environment, scopes });
  }

  async function handleCopy() {
    if (!revealedKey) return;
    try {
      await navigator.clipboard?.writeText(revealedKey.key);
      setCopied(true);
    } catch {
      // Clipboard may be unavailable in non-HTTPS/test environments
    }
  }

  const keys = keysQuery.data?.items ?? [];

  return (
    <section aria-label="API Keys">
      <div className="page-header">
        <div>
          <h1 className="page-title">API Keys</h1>
          <p className="page-subtitle">
            Manage scoped machine credentials for automation and CI/CD pipelines.
          </p>
        </div>
        {isConfigured && (
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setShowForm((prev) => !prev)}
          >
            {showForm ? <X size={15} /> : <Plus size={15} />}
            {showForm ? 'Cancel' : 'New API Key'}
          </button>
        )}
      </div>

      {!isConfigured && (
        <div className="empty-state">
          Sign in and select an organization to manage API keys.
        </div>
      )}

      {isConfigured && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 18 }}>
          {actionError && (
            <div className="alert-error" role="alert">
              {actionError}
            </div>
          )}

          {revealedKey && (
            <div className="banner-secret" role="status" aria-label="API Key Secret">
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                <strong style={{ color: 'var(--emerald-text)' }}>
                  API Key Created — One-Time Secret ({revealedKey.name})
                </strong>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => setRevealedKey(null)}
                  aria-label="Dismiss API key"
                >
                  <X size={13} />
                </button>
              </div>
              <div style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                Copy this key now — it will not be shown again.
              </div>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                <code
                  className="mono"
                  data-testid="api-key-secret-value"
                  style={{
                    padding: '6px 10px',
                    borderRadius: 'var(--radius-sm)',
                    background: 'var(--bg-input)',
                    border: '1px solid var(--emerald-border)',
                    color: 'var(--text-primary)',
                    fontSize: 13,
                  }}
                >
                  {revealedKey.key}
                </code>
                <button type="button" className="btn btn-sm" onClick={handleCopy}>
                  {copied ? <Check size={13} /> : <Copy size={13} />}
                  {copied ? 'Copied' : 'Copy Key'}
                </button>
              </div>
            </div>
          )}

          {showForm && (
            <form className="card" onSubmit={handleSubmit} aria-label="Create API Key Form">
              <p className="card-title">Create API Key</p>
              <div className="form-grid">
                <div className="field" style={{ gridColumn: 'span 2' }}>
                  <label htmlFor="api-key-name">Key Name</label>
                  <input
                    id="api-key-name"
                    className="input"
                    type="text"
                    placeholder="CI Deploy Pipeline"
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    maxLength={100}
                    required
                  />
                </div>
                <div className="field">
                  <label htmlFor="api-key-env">Environment</label>
                  <select
                    id="api-key-env"
                    className="select"
                    value={environment}
                    onChange={(e) => setEnvironment(e.target.value as Env)}
                  >
                    {ENV_OPTIONS.map((env) => (
                      <option key={env} value={env}>
                        {env}
                      </option>
                    ))}
                  </select>
                </div>
              </div>

              <div className="field" style={{ marginTop: 12 }}>
                <label>Scopes</label>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 12 }}>
                  {SCOPE_OPTIONS.map((scope) => (
                    <label key={scope} className="checkbox-row">
                      <input
                        type="checkbox"
                        checked={scopes.includes(scope)}
                        onChange={() => toggleScope(scope)}
                      />
                      <code className="mono">{scope}</code>
                    </label>
                  ))}
                </div>
              </div>

              <div style={{ marginTop: 14, display: 'flex', justifyContent: 'flex-end' }}>
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={createMutation.isPending || !name.trim()}
                >
                  {createMutation.isPending ? 'Creating…' : 'Create Key'}
                </button>
              </div>
            </form>
          )}

          <div className="card">
            <p className="card-title">Organization API Keys</p>
            {keysQuery.isLoading && <div className="empty-state">Loading API keys…</div>}
            {keysQuery.isError && <div className="alert-error">{formatError(keysQuery.error)}</div>}
            {!keysQuery.isLoading && !keysQuery.isError && keys.length === 0 && (
              <div className="empty-state">No API keys created yet.</div>
            )}
            {keys.length > 0 && (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>Name</th>
                      <th>Prefix</th>
                      <th className="hide-mobile">Env</th>
                      <th className="hide-mobile">Scopes</th>
                      <th className="hide-mobile">Last Used</th>
                      <th>Status</th>
                      <th>Actions</th>
                    </tr>
                  </thead>
                  <tbody>
                    {keys.map((k) => {
                      const isRevoked = Boolean(k.revoked_at);
                      return (
                        <tr key={k.id}>
                          <td>{k.name}</td>
                          <td>
                            <code className="mono">{k.key_prefix}…</code>
                          </td>
                          <td className="hide-mobile">
                            <code className="mono">{k.environment}</code>
                          </td>
                          <td className="hide-mobile">
                            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4 }}>
                              {k.scopes.length === 0 ? (
                                <span className="badge badge-zinc">default</span>
                              ) : (
                                k.scopes.map((s) => (
                                  <span key={s} className="badge badge-zinc">
                                    {s}
                                  </span>
                                ))
                              )}
                            </div>
                          </td>
                          <td className="mono hide-mobile">{formatTimestamp(k.last_used_at)}</td>
                          <td>
                            <span className={`badge ${isRevoked ? 'badge-rose' : 'badge-emerald'}`}>
                              {isRevoked ? 'revoked' : 'active'}
                            </span>
                          </td>
                          <td>
                            <button
                              type="button"
                              className="btn btn-sm btn-danger"
                              disabled={isRevoked || revokeMutation.isPending}
                              onClick={() => revokeMutation.mutate(k.id)}
                              aria-label={`Revoke ${k.name}`}
                            >
                              <Trash2 size={12} />
                              Revoke
                            </button>
                          </td>
                        </tr>
                      );
                    })}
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
