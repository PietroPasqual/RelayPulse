import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { ApiClient, ApiRequestError } from '../api/client';
import type { AuditLogView } from '../api/types';
import { DetailDrawer } from '../components/DetailDrawer';
import { useIsMobile } from '../hooks/useIsMobile';

interface AuditLogsPageProps {
  client: ApiClient;
  isConfigured?: boolean;
}

const ACTION_OPTIONS = [
  'all',
  'CREATE',
  'UPDATE',
  'DELETE',
  'MEMBER_ADD',
  'ROLE_CHANGE',
  'MEMBER_REMOVE',
  'REVOKE',
  'REPLAY',
  'ROTATE_SECRET',
] as const;

const RESOURCE_OPTIONS = [
  'all',
  'monitor',
  'incident',
  'webhook_endpoint',
  'webhook_delivery',
  'api_key',
  'organization_member',
  'organization',
] as const;

function formatError(err: unknown): string {
  if (err instanceof ApiRequestError) {
    return `${err.problem.title} (${err.status}): ${err.problem.detail}`;
  }
  if (err instanceof Error) return err.message;
  return 'An unexpected error occurred.';
}

function formatTimestamp(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString();
}

function formatJson(value: unknown): string {
  if (value === undefined || value === null) return '—';
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

export function AuditLogsPage({ client, isConfigured = true }: AuditLogsPageProps) {
  const isMobile = useIsMobile(768);
  const [actionFilter, setActionFilter] = useState<string>('all');
  const [resourceFilter, setResourceFilter] = useState<string>('all');
  const [cursorStack, setCursorStack] = useState<Array<string | undefined>>([undefined]);
  const [selected, setSelected] = useState<AuditLogView | null>(null);
  const [diffTab, setDiffTab] = useState<'before' | 'after'>('after');

  const currentCursor = cursorStack[cursorStack.length - 1];

  const logsQuery = useQuery({
    queryKey: ['audit-logs', actionFilter, resourceFilter, currentCursor],
    queryFn: () =>
      client.getAuditLogs({
        action: actionFilter === 'all' ? undefined : actionFilter,
        resource_type: resourceFilter === 'all' ? undefined : resourceFilter,
        cursor: currentCursor,
        limit: 25,
      }),
    enabled: isConfigured,
  });

  function resetPagination() {
    setCursorStack([undefined]);
    setSelected(null);
  }

  const items = logsQuery.data?.items ?? [];
  const nextCursor = logsQuery.data?.next_cursor ?? null;

  return (
    <section aria-label="Audit Logs">
      <div className="page-header">
        <div>
          <h1 className="page-title">Audit Logs</h1>
          <p className="page-subtitle">
            Immutable trail of administrative actions and before/after state snapshots.
          </p>
        </div>
      </div>

      {!isConfigured && (
        <div className="empty-state">
          Sign in and select an organization (or enable Demo Mode) to inspect audit logs.
        </div>
      )}

      {isConfigured && (
        <div className="card">
          <div className="filters-bar">
            <div className="filter-group">
              <label htmlFor="audit-action-filter">Action</label>
              <select
                id="audit-action-filter"
                className="select"
                value={actionFilter}
                onChange={(e) => {
                  setActionFilter(e.target.value);
                  resetPagination();
                }}
              >
                {ACTION_OPTIONS.map((a) => (
                  <option key={a} value={a}>
                    {a === 'all' ? 'All actions' : a}
                  </option>
                ))}
              </select>
            </div>

            <div className="filter-group">
              <label htmlFor="audit-resource-filter">Resource Type</label>
              <select
                id="audit-resource-filter"
                className="select"
                value={resourceFilter}
                onChange={(e) => {
                  setResourceFilter(e.target.value);
                  resetPagination();
                }}
              >
                {RESOURCE_OPTIONS.map((r) => (
                  <option key={r} value={r}>
                    {r === 'all' ? 'All resources' : r}
                  </option>
                ))}
              </select>
            </div>
          </div>

          {logsQuery.isLoading && (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              <div className="skeleton" style={{ height: 34 }} />
              <div className="skeleton" style={{ height: 34 }} />
              <div className="skeleton" style={{ height: 34 }} />
            </div>
          )}
          {logsQuery.isError && <div className="alert-error">{formatError(logsQuery.error)}</div>}

          {!logsQuery.isLoading && !logsQuery.isError && (
            <>
              {items.length === 0 ? (
                <div className="empty-state">No audit logs match the current filters.</div>
              ) : (
                <>
                  {!isMobile && (
                  <div className="table-wrap desktop-only-table">
                    <table className="table">
                      <thead>
                        <tr>
                          <th>Action</th>
                          <th>Resource</th>
                          <th className="hide-mobile">Actor</th>
                          <th className="hide-mobile">Time</th>
                          <th></th>
                        </tr>
                      </thead>
                      <tbody>
                        {items.map((entry) => (
                          <tr
                            key={entry.id}
                            className={selected?.id === entry.id ? 'row-selected' : undefined}
                          >
                            <td>
                              <span className="badge badge-sky">{entry.action}</span>
                            </td>
                            <td>
                              <div className="mono" style={{ fontSize: 12 }}>
                                {entry.resource_type}
                              </div>
                              <div
                                className="mono cell-truncate"
                                style={{ fontSize: 11, color: 'var(--text-muted)' }}
                              >
                                {entry.resource_id}
                              </div>
                            </td>
                            <td className="mono hide-mobile">
                              <span className="badge badge-zinc">{entry.actor_type}</span>
                            </td>
                            <td className="mono hide-mobile" style={{ fontSize: 11.5 }}>
                              {formatTimestamp(entry.created_at)}
                            </td>
                            <td>
                              <button
                                type="button"
                                className="btn btn-sm"
                                onClick={() => setSelected(entry)}
                              >
                                Inspect
                              </button>
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                  )}

                  {isMobile && (
                  <div className="mobile-cards-list">
                    {items.map((entry) => (
                      <div key={entry.id} className="mobile-card">
                        <div className="mobile-card-top">
                          <span className="badge badge-sky">{entry.action}</span>
                          <span className="badge badge-zinc">{entry.actor_type}</span>
                        </div>
                        <div className="mono" style={{ fontSize: 12 }}>
                          {entry.resource_type}
                        </div>
                        <div className="mono" style={{ fontSize: 11, color: 'var(--text-muted)', wordBreak: 'break-all' }}>
                          {entry.resource_id}
                        </div>
                        <div className="mobile-card-actions">
                          <button
                            type="button"
                            className="btn btn-sm"
                            style={{ flex: 1 }}
                            onClick={() => setSelected(entry)}
                          >
                            Inspect
                          </button>
                        </div>
                      </div>
                    ))}
                  </div>
                  )}

                  <div
                    style={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      marginTop: 12,
                      gap: 8,
                    }}
                  >
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={cursorStack.length <= 1}
                      onClick={() => setCursorStack((prev) => prev.slice(0, -1))}
                    >
                      Previous
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={!nextCursor}
                      onClick={() => {
                        if (nextCursor) setCursorStack((prev) => [...prev, nextCursor]);
                      }}
                    >
                      Next
                    </button>
                  </div>
                </>
              )}
            </>
          )}
        </div>
      )}

      <DetailDrawer
        open={Boolean(selected)}
        title={selected ? `${selected.action} · ${selected.resource_type}` : 'Audit Entry'}
        badge={selected && <span className="badge badge-zinc">{selected.actor_type}</span>}
        onClose={() => setSelected(null)}
      >
        {selected && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
            <div className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)', wordBreak: 'break-all' }}>
              ID: {selected.id} · Resource: {selected.resource_id}
              {selected.actor_id && ` · Actor: ${selected.actor_id}`}
              <div>{formatTimestamp(selected.created_at)}</div>
            </div>

            <div className="segmented mobile-only-tabs" role="group" aria-label="Diff view">
              <button
                type="button"
                aria-pressed={diffTab === 'before'}
                onClick={() => setDiffTab('before')}
              >
                Before
              </button>
              <button
                type="button"
                aria-pressed={diffTab === 'after'}
                onClick={() => setDiffTab('after')}
              >
                After
              </button>
            </div>

            <div className="audit-diff-grid">
              <div className={diffTab === 'after' ? 'hide-mobile' : undefined}>
                <p className="card-title" style={{ marginBottom: 6 }}>
                  Before State
                </p>
                <pre className="code-block">{formatJson(selected.before_state)}</pre>
              </div>

              <div className={diffTab === 'before' ? 'hide-mobile' : undefined}>
                <p className="card-title" style={{ marginBottom: 6 }}>
                  After State
                </p>
                <pre className="code-block">{formatJson(selected.after_state)}</pre>
              </div>
            </div>
          </div>
        )}
      </DetailDrawer>
    </section>
  );
}
