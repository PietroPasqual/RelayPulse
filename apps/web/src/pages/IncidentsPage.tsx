import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { CheckCircle2, MessageSquarePlus } from 'lucide-react';
import { ApiClient, ApiRequestError } from '../api/client';

interface IncidentsPageProps {
  client: ApiClient;
  isConfigured?: boolean;
}

const STATUS_OPTIONS = [
  { value: 'all', label: 'All statuses' },
  { value: 'open', label: 'open' },
  { value: 'acknowledged', label: 'acknowledged' },
  { value: 'resolved', label: 'resolved' },
] as const;

function incidentStatusBadge(status: string): string {
  switch (status) {
    case 'open':
      return 'badge-rose';
    case 'acknowledged':
      return 'badge-amber';
    case 'resolved':
      return 'badge-emerald';
    default:
      return 'badge-zinc';
  }
}

function severityBadge(severity: string): string {
  switch (severity) {
    case 'critical':
      return 'badge-rose';
    case 'major':
      return 'badge-amber';
    case 'minor':
    default:
      return 'badge-sky';
  }
}

function formatError(err: unknown): string {
  if (err instanceof ApiRequestError) {
    return `${err.problem.title} (${err.status}): ${err.problem.detail}`;
  }
  if (err instanceof Error) return err.message;
  return 'An unexpected error occurred.';
}

function formatDuration(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds)) return '—';
  if (seconds < 60) return `${seconds}s`;
  const mins = Math.floor(seconds / 60);
  const rem = seconds % 60;
  return `${mins}m ${rem}s`;
}

function formatTimestamp(iso: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString();
}

export function IncidentsPage({ client, isConfigured = true }: IncidentsPageProps) {
  const queryClient = useQueryClient();

  const [statusFilter, setStatusFilter] = useState<string>('all');
  const [cursorStack, setCursorStack] = useState<Array<string | undefined>>([undefined]);
  const [selectedIncidentId, setSelectedIncidentId] = useState<string | null>(null);
  const [updateMessage, setUpdateMessage] = useState('');
  const [isPublic, setIsPublic] = useState(true);
  const [actionError, setActionError] = useState<string | null>(null);

  const currentCursor = cursorStack[cursorStack.length - 1];

  const monitorsQuery = useQuery({
    queryKey: ['monitors', 'lookup'],
    queryFn: () =>
      typeof client.getMonitors === 'function'
        ? client.getMonitors()
        : Promise.resolve({ items: [], next_cursor: null }),
    enabled: isConfigured,
  });

  const monitorNames = new Map(
    (monitorsQuery.data?.items ?? []).map((m) => [m.id, m.name]),
  );

  const incidentsQuery = useQuery({
    queryKey: ['incidents', statusFilter, currentCursor],
    queryFn: () =>
      client.getIncidents({
        status: statusFilter === 'all' ? undefined : statusFilter,
        cursor: currentCursor,
      }),
    enabled: isConfigured,
    refetchInterval: 30_000,
  });

  const detailQuery = useQuery({
    queryKey: ['incident', selectedIncidentId],
    queryFn: () => client.getIncident(selectedIncidentId!),
    enabled: isConfigured && Boolean(selectedIncidentId),
  });

  const ackMutation = useMutation({
    mutationFn: (incidentId: string) => client.ackIncident(incidentId),
    onSuccess: (_data, incidentId) => {
      setActionError(null);
      void queryClient.invalidateQueries({ queryKey: ['incidents'] });
      void queryClient.invalidateQueries({ queryKey: ['incident', incidentId] });
    },
    onError: (err) => {
      setActionError(formatError(err));
    },
  });

  const postUpdateMutation = useMutation({
    mutationFn: ({
      incidentId,
      message,
      is_public,
    }: {
      incidentId: string;
      message: string;
      is_public: boolean;
    }) => client.postIncidentUpdate(incidentId, { message, is_public }),
    onSuccess: (_data, vars) => {
      setActionError(null);
      setUpdateMessage('');
      void queryClient.invalidateQueries({ queryKey: ['incident', vars.incidentId] });
    },
    onError: (err) => {
      setActionError(formatError(err));
    },
  });

  const handlePostUpdate = (e: FormEvent) => {
    e.preventDefault();
    if (!selectedIncidentId || !updateMessage.trim()) return;
    setActionError(null);
    postUpdateMutation.mutate({
      incidentId: selectedIncidentId,
      message: updateMessage.trim(),
      is_public: isPublic,
    });
  };

  const incidents = incidentsQuery.data?.items ?? [];
  const nextCursor = incidentsQuery.data?.next_cursor ?? null;
  const detail = detailQuery.data;

  return (
    <section aria-label="Incidents">
      <div className="page-header">
        <div>
          <h1 className="page-title">Incidents</h1>
          <p className="page-subtitle">
            Active outages, acknowledgements, and timeline updates.
          </p>
        </div>
      </div>

      {!isConfigured && (
        <div className="card" style={{ marginBottom: 16 }}>
          <p style={{ margin: 0, color: 'var(--text-secondary)' }}>
            Sign in and select an organization (or enable Demo Mode) to inspect incidents.
          </p>
        </div>
      )}

      {actionError && (
        <div className="alert-error" role="alert" style={{ marginBottom: 16 }}>
          {actionError}
        </div>
      )}

      {isConfigured && (
        <>
          <div className="filters-bar">
            <div className="filter-group">
              <label htmlFor="incident-status-filter">Status</label>
              <select
                id="incident-status-filter"
                className="select"
                value={statusFilter}
                onChange={(e) => {
                  setStatusFilter(e.target.value);
                  setCursorStack([undefined]);
                }}
              >
                {STATUS_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>
          </div>

          {incidentsQuery.isError && (
            <div className="alert-error" role="alert" style={{ marginBottom: 16 }}>
              {formatError(incidentsQuery.error)}
            </div>
          )}

          <div className="split-layout">
            <div>
              {incidentsQuery.isLoading ? (
                <div className="card">Loading incidents…</div>
              ) : incidents.length === 0 ? (
                <div className="empty-state">No incidents found for the selected status.</div>
              ) : (
                <>
                <div className="table-wrap">
                  <table className="table">
                    <thead>
                      <tr>
                        <th>Monitor</th>
                        <th>Status</th>
                        <th className="hide-mobile">Severity</th>
                        <th className="hide-mobile">Root Cause</th>
                        <th className="hide-mobile">Opened</th>
                        <th className="hide-mobile">MTTR</th>
                        <th></th>
                      </tr>
                    </thead>
                    <tbody>
                      {incidents.map((inc) => {
                        const isSelected = inc.id === selectedIncidentId;
                        const monitorLabel =
                          monitorNames.get(inc.monitor_id) ?? inc.monitor_id;
                        return (
                          <tr key={inc.id} className={isSelected ? 'row-selected' : undefined}>
                            <td title={inc.monitor_id} style={{ fontWeight: 500 }}>
                              {monitorLabel}
                            </td>
                            <td>
                              <span className={`badge ${incidentStatusBadge(inc.status)}`}>
                                {inc.status}
                              </span>
                            </td>
                            <td className="hide-mobile">
                              <span className={`badge ${severityBadge(inc.severity)}`}>
                                {inc.severity}
                              </span>
                            </td>
                            <td
                              className="hide-mobile cell-truncate"
                              title={inc.root_cause ?? undefined}
                              style={{ color: 'var(--text-secondary)' }}
                            >
                              {inc.root_cause ?? '—'}
                            </td>
                            <td className="mono hide-mobile" style={{ fontSize: 11.5, whiteSpace: 'nowrap' }}>
                              {formatTimestamp(inc.opened_at)}
                            </td>
                            <td className="mono hide-mobile" style={{ fontSize: 12, whiteSpace: 'nowrap' }}>
                              {formatDuration(inc.mttr_seconds)}
                            </td>
                            <td>
                              <button
                                type="button"
                                className="btn btn-sm"
                                aria-pressed={isSelected}
                                onClick={() => setSelectedIncidentId(inc.id)}
                              >
                                Inspect
                              </button>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
                {(cursorStack.length > 1 || nextCursor) && (
                  <div style={{ display: 'flex', justifyContent: 'space-between', marginTop: 12, gap: 8 }}>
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
                )}
                </>
              )}
            </div>

            <div className="card" data-testid="incident-detail-panel">
              {!selectedIncidentId ? (
                <div className="empty-state">
                  Select an incident to view its timeline, acknowledge, or post updates.
                </div>
              ) : detailQuery.isLoading ? (
                <div>Loading incident details…</div>
              ) : detailQuery.isError ? (
                <div className="alert-error" role="alert">
                  {formatError(detailQuery.error)}
                </div>
              ) : detail ? (
                <div>
                  <div
                    style={{
                      display: 'flex',
                      flexWrap: 'wrap',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 10,
                      marginBottom: 14,
                    }}
                  >
                    <div>
                      <h2 className="card-title" style={{ marginBottom: 4 }}>
                        Incident {detail.id}
                      </h2>
                      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                        <span className={`badge ${incidentStatusBadge(detail.status)}`}>
                          {detail.status}
                        </span>
                        <span className={`badge ${severityBadge(detail.severity)}`}>
                          {detail.severity}
                        </span>
                      </div>
                    </div>

                    {detail.status === 'open' && (
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        disabled={ackMutation.isPending}
                        onClick={() => ackMutation.mutate(detail.id)}
                      >
                        <CheckCircle2 size={14} />
                        {ackMutation.isPending ? 'Acknowledging…' : 'Acknowledge'}
                      </button>
                    )}
                  </div>

                  <div
                    style={{
                      display: 'grid',
                      gridTemplateColumns: 'repeat(2, minmax(0, 1fr))',
                      gap: 8,
                      marginBottom: 16,
                      fontSize: 12,
                      color: 'var(--text-secondary)',
                    }}
                  >
                    <div>
                      <span style={{ color: 'var(--text-muted)' }}>Monitor: </span>
                      <span title={detail.monitor_id} style={{ fontWeight: 500 }}>
                        {monitorNames.get(detail.monitor_id) ?? detail.monitor_id}
                      </span>
                    </div>
                    <div>
                      <span style={{ color: 'var(--text-muted)' }}>MTTR: </span>
                      <span className="mono">{formatDuration(detail.mttr_seconds)}</span>
                    </div>
                    <div>
                      <span style={{ color: 'var(--text-muted)' }}>Opened: </span>
                      <span className="mono">{formatTimestamp(detail.opened_at)}</span>
                    </div>
                    <div>
                      <span style={{ color: 'var(--text-muted)' }}>Root cause: </span>
                      <span>{detail.root_cause ?? '—'}</span>
                    </div>
                  </div>

                  <h3 className="card-title">Timeline</h3>
                  {detail.updates.length === 0 ? (
                    <div className="empty-state" style={{ marginBottom: 16 }}>
                      No timeline updates posted yet.
                    </div>
                  ) : (
                    <div className="timeline" style={{ marginBottom: 16 }}>
                      {detail.updates.map((u) => (
                        <div key={u.id} className="timeline-item">
                          <div
                            style={{
                              display: 'flex',
                              justifyContent: 'space-between',
                              alignItems: 'center',
                              gap: 8,
                              marginBottom: 6,
                            }}
                          >
                            <span className={`badge ${u.is_public ? 'badge-sky' : 'badge-zinc'}`}>
                              {u.is_public ? 'public' : 'internal'}
                            </span>
                            <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                              {formatTimestamp(u.created_at)}
                            </span>
                          </div>
                          <p style={{ margin: 0, fontSize: 13 }}>{u.message}</p>
                        </div>
                      ))}
                    </div>
                  )}

                  <form onSubmit={handlePostUpdate}>
                    <h3 className="card-title">Post Update</h3>
                    <div className="field" style={{ marginBottom: 10 }}>
                      <label htmlFor="incident-update-msg">Message</label>
                      <textarea
                        id="incident-update-msg"
                        className="textarea"
                        rows={3}
                        required
                        placeholder="Investigating elevated error rates on upstream..."
                        value={updateMessage}
                        onChange={(e) => setUpdateMessage(e.target.value)}
                      />
                    </div>
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 10,
                        flexWrap: 'wrap',
                      }}
                    >
                      <label className="checkbox-row">
                        <input
                          type="checkbox"
                          checked={isPublic}
                          onChange={(e) => setIsPublic(e.target.checked)}
                        />
                        <span>Public (visible on status page)</span>
                      </label>
                      <button
                        type="submit"
                        className="btn btn-primary btn-sm"
                        disabled={postUpdateMutation.isPending}
                      >
                        <MessageSquarePlus size={14} />
                        {postUpdateMutation.isPending ? 'Posting…' : 'Post Update'}
                      </button>
                    </div>
                  </form>
                </div>
              ) : null}
            </div>
          </div>
        </>
      )}
    </section>
  );
}
