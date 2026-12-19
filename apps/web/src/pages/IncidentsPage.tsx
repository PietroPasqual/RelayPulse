import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { CheckCircle2, Send } from 'lucide-react';
import { ApiClient, ApiRequestError } from '../api/client';
import { DetailDrawer } from '../components/DetailDrawer';
import { useToast } from '../components/ToastProvider';
import { useIsMobile } from '../hooks/useIsMobile';

interface IncidentsPageProps {
  client: ApiClient;
  isConfigured?: boolean;
  initialStatusFilter?: string;
}

const STATUS_OPTIONS = [
  { value: 'all', label: 'All' },
  { value: 'open', label: 'Open' },
  { value: 'acknowledged', label: 'Acknowledged' },
  { value: 'resolved', label: 'Resolved' },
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

function incidentRowClass(status: string): string {
  switch (status) {
    case 'open':
      return 'incident-open';
    case 'acknowledged':
      return 'incident-acknowledged';
    case 'resolved':
      return 'incident-resolved';
    default:
      return '';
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
  return rem === 0 ? `${mins}m` : `${mins}m ${rem}s`;
}

function formatTimestamp(iso: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString();
}

export function IncidentsPage({
  client,
  isConfigured = true,
  initialStatusFilter = 'all',
}: IncidentsPageProps) {
  const queryClient = useQueryClient();
  const { pushToast } = useToast();
  const isMobile = useIsMobile(768);

  const [statusFilter, setStatusFilter] = useState<string>(initialStatusFilter);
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
      pushToast('Incident acknowledged', 'success');
      void queryClient.invalidateQueries({ queryKey: ['incidents'] });
      void queryClient.invalidateQueries({ queryKey: ['incident', incidentId] });
    },
    onError: (err) => {
      setActionError(formatError(err));
      pushToast('Failed to acknowledge incident', 'error');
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
      pushToast('Update posted', 'success');
      void queryClient.invalidateQueries({ queryKey: ['incident', vars.incidentId] });
    },
    onError: (err) => {
      setActionError(formatError(err));
      pushToast('Failed to post update', 'error');
    },
  });

  const handlePostUpdate = (e: FormEvent) => {
    e.preventDefault();
    if (!selectedIncidentId || !updateMessage.trim()) return;
    postUpdateMutation.mutate({
      incidentId: selectedIncidentId,
      message: updateMessage.trim(),
      is_public: isPublic,
    });
  };

  const incidents = incidentsQuery.data?.items ?? [];
  const nextCursor = incidentsQuery.data?.next_cursor ?? null;
  const detail = detailQuery.data;

  const drawerMonitorName = detail
    ? (monitorNames.get(detail.monitor_id) ?? detail.monitor_id)
    : selectedIncidentId ?? '';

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
        <div className="empty-state">
          Sign in and select an organization (or enable Demo Mode) to inspect incidents.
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
            <div className="pills-row" role="group" aria-label="Filter incidents by status">
              {STATUS_OPTIONS.map((opt) => (
                <button
                  key={opt.value}
                  type="button"
                  className={`pill${statusFilter === opt.value ? ' active' : ''}`}
                  aria-pressed={statusFilter === opt.value}
                  onClick={() => {
                    setStatusFilter(opt.value);
                    setCursorStack([undefined]);
                  }}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>

          {incidentsQuery.isError && (
            <div className="alert-error" role="alert" style={{ marginBottom: 16 }}>
              {formatError(incidentsQuery.error)}
            </div>
          )}

          {incidentsQuery.isLoading ? (
            <div className="card" style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              <div className="skeleton" style={{ height: 34 }} />
              <div className="skeleton" style={{ height: 34 }} />
              <div className="skeleton" style={{ height: 34 }} />
            </div>
          ) : incidents.length === 0 ? (
            <div className="empty-state">No incidents found for the selected status.</div>
          ) : (
            <>
              {/* Desktop Table */}
              {!isMobile && (
              <div className="table-wrap desktop-only-table">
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
                        <tr
                          key={inc.id}
                          className={`${incidentRowClass(inc.status)}${isSelected ? ' row-selected' : ''}`}
                        >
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
              )}

              {/* Mobile Stacked Cards */}
              {isMobile && (
              <div className="mobile-cards-list">
                {incidents.map((inc) => {
                  const monitorLabel =
                    monitorNames.get(inc.monitor_id) ?? inc.monitor_id;
                  return (
                    <div
                      key={inc.id}
                      className={`mobile-card ${incidentRowClass(inc.status)}`}
                    >
                      <div className="mobile-card-top">
                        <strong>{monitorLabel}</strong>
                        <span className={`badge ${incidentStatusBadge(inc.status)}`}>
                          {inc.status}
                        </span>
                      </div>
                      {inc.root_cause && (
                        <div style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                          {inc.root_cause}
                        </div>
                      )}
                      <div className="mobile-card-meta">
                        <span>{inc.severity}</span>
                        <span>{formatDuration(inc.mttr_seconds)}</span>
                        <span>{formatTimestamp(inc.opened_at)}</span>
                      </div>
                      <div className="mobile-card-actions">
                        <button
                          type="button"
                          className="btn btn-sm"
                          style={{ flex: 1 }}
                          onClick={() => setSelectedIncidentId(inc.id)}
                        >
                          Inspect
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
              )}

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

          <DetailDrawer
            open={Boolean(selectedIncidentId)}
            title={detail ? drawerMonitorName : 'Incident details'}
            badge={
              detail && (
                <span className={`badge ${incidentStatusBadge(detail.status)}`}>
                  {detail.status}
                </span>
              )
            }
            headerActions={
              detail?.status === 'open' ? (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={ackMutation.isPending}
                  onClick={() => ackMutation.mutate(detail.id)}
                >
                  <CheckCircle2 size={14} />
                  {ackMutation.isPending ? 'Acknowledging…' : 'Acknowledge'}
                </button>
              ) : undefined
            }
            onClose={() => setSelectedIncidentId(null)}
            testId="incident-detail-panel"
            footer={
              detail && (
                <form onSubmit={handlePostUpdate} style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                  <textarea
                    id="inc-update-msg"
                    className="textarea"
                    rows={2}
                    required
                    aria-label="Message"
                    placeholder="Investigating elevated 5xx error rates…"
                    value={updateMessage}
                    onChange={(e) => setUpdateMessage(e.target.value)}
                  />
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10, flexWrap: 'wrap' }}>
                    <label className="checkbox-row">
                      <input
                        type="checkbox"
                        checked={isPublic}
                        onChange={(e) => setIsPublic(e.target.checked)}
                      />
                      <span>Public update (visible on Status Page)</span>
                    </label>
                    <button
                      type="submit"
                      className="btn btn-primary btn-sm"
                      disabled={postUpdateMutation.isPending || !updateMessage.trim()}
                    >
                      <Send size={13} />
                      {postUpdateMutation.isPending ? 'Posting…' : 'Post Update'}
                    </button>
                  </div>
                </form>
              )
            }
          >
            {detailQuery.isLoading ? (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                <div className="skeleton" style={{ height: 60 }} />
                <div className="skeleton" style={{ height: 80 }} />
              </div>
            ) : detailQuery.isError ? (
              <div className="alert-error" role="alert">
                {formatError(detailQuery.error)}
              </div>
            ) : detail ? (
              <div>
                <div
                  style={{
                    display: 'flex',
                    gap: 6,
                    flexWrap: 'wrap',
                    marginBottom: 14,
                  }}
                >
                  <span className={`badge ${severityBadge(detail.severity)}`}>
                    {detail.severity}
                  </span>
                  <span className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                    {detail.id}
                  </span>
                </div>

                <div
                  style={{
                    display: 'grid',
                    gridTemplateColumns: 'repeat(2, minmax(0, 1fr))',
                    gap: 10,
                    marginBottom: 18,
                    fontSize: 12.5,
                    color: 'var(--text-secondary)',
                  }}
                >
                  <div>
                    <div className="metric-label">Monitor</div>
                    <div title={detail.monitor_id} style={{ fontWeight: 500, color: 'var(--text-primary)' }}>
                      {drawerMonitorName}
                    </div>
                  </div>
                  <div>
                    <div className="metric-label">MTTR</div>
                    <div className="mono" style={{ color: 'var(--text-primary)' }}>
                      {formatDuration(detail.mttr_seconds)}
                    </div>
                  </div>
                  <div>
                    <div className="metric-label">Opened</div>
                    <div className="mono" style={{ color: 'var(--text-primary)' }}>
                      {formatTimestamp(detail.opened_at)}
                    </div>
                  </div>
                  <div>
                    <div className="metric-label">Root cause</div>
                    <div style={{ color: 'var(--text-primary)' }}>{detail.root_cause ?? '—'}</div>
                  </div>
                </div>

                <h3 className="card-title">Timeline</h3>
                {detail.updates.length === 0 ? (
                  <div className="empty-state">No timeline updates posted yet.</div>
                ) : (
                  <div className="timeline">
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
              </div>
            ) : null}
          </DetailDrawer>
        </>
      )}
    </section>
  );
}
