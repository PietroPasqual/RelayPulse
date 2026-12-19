import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { BarChart3, Pause, Play, Plus, Trash2, X } from 'lucide-react';
import { ApiClient, ApiRequestError } from '../api/client';
import type { CreateMonitorInput, Env, MetricsWindow, MonitorView } from '../api/types';
import { LatencyChart } from '../components/LatencyChart';

interface MonitorsPageProps {
  client: ApiClient;
  isConfigured?: boolean;
}

interface HeaderPair {
  key: string;
  value: string;
}

const ENV_OPTIONS: Array<{ value: 'all' | Env; label: string }> = [
  { value: 'all', label: 'All environments' },
  { value: 'production', label: 'production' },
  { value: 'staging', label: 'staging' },
  { value: 'development', label: 'development' },
];

const STATUS_OPTIONS = [
  { value: 'all', label: 'All statuses' },
  { value: 'pending', label: 'pending' },
  { value: 'up', label: 'up' },
  { value: 'degraded', label: 'degraded' },
  { value: 'down', label: 'down' },
  { value: 'paused', label: 'paused' },
] as const;

const WINDOWS: MetricsWindow[] = ['24h', '7d', '30d', '90d'];

function relativeTime(iso: string | null): string {
  if (!iso) return 'never';
  const diffSec = Math.round((Date.now() - new Date(iso).getTime()) / 1000);
  if (diffSec < 60) return 'just now';
  const min = Math.round(diffSec / 60);
  if (min < 60) return `${min} min ago`;
  const hours = Math.round(min / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.round(hours / 24)} d ago`;
}

function summarizeMonitors(items: MonitorView[]) {
  const counts = { up: 0, degraded: 0, down: 0, pending: 0, paused: 0 };
  let lastChecked: string | null = null;
  for (const m of items) {
    if (m.status in counts) counts[m.status as keyof typeof counts] += 1;
    if (m.last_checked_at && (!lastChecked || m.last_checked_at > lastChecked)) {
      lastChecked = m.last_checked_at;
    }
  }
  return { total: items.length, counts, lastChecked };
}

function statusBadgeClass(status: string): string {
  switch (status) {
    case 'up':
    case 'active':
      return 'badge-emerald';
    case 'degraded':
      return 'badge-amber';
    case 'down':
      return 'badge-rose';
    case 'pending':
      return 'badge-sky';
    case 'paused':
    default:
      return 'badge-zinc';
  }
}

function formatError(err: unknown): string {
  if (err instanceof ApiRequestError) {
    return `${err.problem.title} (${err.status}): ${err.problem.detail}`;
  }
  if (err instanceof Error) return err.message;
  return 'An unexpected error occurred.';
}

function formatMs(value: number | null): string {
  if (value === null || !Number.isFinite(value)) return '—';
  return `${Math.round(value)} ms`;
}

function formatPct(value: number | null): string {
  if (value === null || !Number.isFinite(value)) return '—';
  return `${value.toFixed(2)}%`;
}

export function MonitorsPage({ client, isConfigured = true }: MonitorsPageProps) {
  const queryClient = useQueryClient();

  const [envFilter, setEnvFilter] = useState<'all' | Env>('all');
  const [statusFilter, setStatusFilter] = useState<string>('all');
  const [selectedMonitorId, setSelectedMonitorId] = useState<string | null>(null);
  const [metricsWindow, setMetricsWindow] = useState<MetricsWindow>('24h');
  const [showCreateForm, setShowCreateForm] = useState(false);

  // Create form state
  const [name, setName] = useState('');
  const [url, setUrl] = useState('');
  const [environment, setEnvironment] = useState<Env>('production');
  const [method, setMethod] = useState('GET');
  const [intervalSec, setIntervalSec] = useState('60');
  const [degradedMs, setDegradedMs] = useState('1500');
  const [isPublic, setIsPublic] = useState(true);
  const [headers, setHeaders] = useState<HeaderPair[]>([]);
  const [actionError, setActionError] = useState<string | null>(null);

  const monitorsQuery = useQuery({
    queryKey: ['monitors', envFilter, statusFilter],
    queryFn: () =>
      client.getMonitors({
        env: envFilter === 'all' ? undefined : envFilter,
        status: statusFilter === 'all' ? undefined : statusFilter,
      }),
    enabled: isConfigured,
    refetchInterval: 30_000,
  });

  const monitors = monitorsQuery.data?.items ?? [];
  const selectedMonitor = monitors.find((m) => m.id === selectedMonitorId) ?? null;

  const metricsQuery = useQuery({
    queryKey: ['monitor-metrics', selectedMonitorId, metricsWindow],
    queryFn: () => client.getMonitorMetrics(selectedMonitorId!, metricsWindow),
    enabled: isConfigured && Boolean(selectedMonitorId),
    refetchInterval: 30_000,
  });

  const createMutation = useMutation({
    mutationFn: (input: CreateMonitorInput) => client.createMonitor(input),
    onSuccess: (created) => {
      setActionError(null);
      setName('');
      setUrl('');
      setEnvironment('production');
      setMethod('GET');
      setIntervalSec('60');
      setDegradedMs('1500');
      setIsPublic(true);
      setHeaders([]);
      setShowCreateForm(false);
      setSelectedMonitorId(created.id);
      void queryClient.invalidateQueries({ queryKey: ['monitors'] });
    },
    onError: (err) => {
      setActionError(formatError(err));
    },
  });

  const patchMutation = useMutation({
    mutationFn: ({ id, status }: { id: string; status: 'paused' | 'active' }) =>
      client.patchMonitor(id, { status }),
    onSuccess: () => {
      setActionError(null);
      void queryClient.invalidateQueries({ queryKey: ['monitors'] });
    },
    onError: (err) => {
      setActionError(formatError(err));
    },
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => client.deleteMonitor(id),
    onSuccess: (_data, deletedId) => {
      setActionError(null);
      if (selectedMonitorId === deletedId) {
        setSelectedMonitorId(null);
      }
      void queryClient.invalidateQueries({ queryKey: ['monitors'] });
    },
    onError: (err) => {
      setActionError(formatError(err));
    },
  });

  const handleCreateSubmit = (e: FormEvent) => {
    e.preventDefault();
    setActionError(null);

    const headerMap: Record<string, string> = {};
    for (const pair of headers) {
      const k = pair.key.trim();
      if (k) {
        headerMap[k] = pair.value;
      }
    }

    const input: CreateMonitorInput = {
      name: name.trim(),
      url: url.trim(),
      environment,
      method,
      interval_sec: Number(intervalSec) || 60,
      degraded_ms: Number(degradedMs) || 1500,
      is_public: isPublic,
      ...(Object.keys(headerMap).length > 0 ? { headers: headerMap } : {}),
    };

    createMutation.mutate(input);
  };

  const togglePause = (monitor: MonitorView) => {
    const nextStatus = monitor.status === 'paused' ? 'active' : 'paused';
    patchMutation.mutate({ id: monitor.id, status: nextStatus });
  };

  return (
    <section aria-label="Monitors">
      <div className="page-header">
        <div>
          <h1 className="page-title">Monitors</h1>
          <p className="page-subtitle">
            HTTP uptime checks, latency percentiles, and SLA metrics.
          </p>
        </div>
        <button
          type="button"
          className="btn btn-primary"
          onClick={() => {
            setActionError(null);
            setShowCreateForm((v) => !v);
          }}
        >
          {showCreateForm ? <X size={15} /> : <Plus size={15} />}
          {showCreateForm ? 'Cancel' : 'New Monitor'}
        </button>
      </div>

      {!isConfigured && (
        <div className="card" style={{ marginBottom: 16 }}>
          <p style={{ margin: 0, color: 'var(--text-secondary)' }}>
            Configure your Org ID and Bearer Token in the connection bar above to inspect and manage monitors.
          </p>
        </div>
      )}

      {actionError && (
        <div className="alert-error" role="alert" style={{ marginBottom: 16 }}>
          {actionError}
        </div>
      )}

      {showCreateForm && (
        <form className="card" onSubmit={handleCreateSubmit} style={{ marginBottom: 20 }}>
          <h2 className="card-title">Create Monitor</h2>
          <div className="form-grid">
            <div className="field">
              <label htmlFor="mon-name">Name</label>
              <input
                id="mon-name"
                className="input"
                type="text"
                required
                placeholder="Payments API"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </div>

            <div className="field">
              <label htmlFor="mon-url">URL</label>
              <input
                id="mon-url"
                className="input"
                type="url"
                required
                placeholder="https://api.example.com/health"
                value={url}
                onChange={(e) => setUrl(e.target.value)}
              />
            </div>

            <div className="field">
              <label htmlFor="mon-env">Environment</label>
              <select
                id="mon-env"
                className="select"
                value={environment}
                onChange={(e) => setEnvironment(e.target.value as Env)}
              >
                <option value="production">production</option>
                <option value="staging">staging</option>
                <option value="development">development</option>
              </select>
            </div>

            <div className="field">
              <label htmlFor="mon-method">Method</label>
              <select
                id="mon-method"
                className="select"
                value={method}
                onChange={(e) => setMethod(e.target.value)}
              >
                <option value="GET">GET</option>
                <option value="POST">POST</option>
                <option value="HEAD">HEAD</option>
                <option value="PUT">PUT</option>
                <option value="DELETE">DELETE</option>
              </select>
            </div>

            <div className="field">
              <label htmlFor="mon-interval">Interval (sec)</label>
              <input
                id="mon-interval"
                className="input"
                type="number"
                min={10}
                required
                value={intervalSec}
                onChange={(e) => setIntervalSec(e.target.value)}
              />
            </div>

            <div className="field">
              <label htmlFor="mon-degraded">Degraded Threshold (ms)</label>
              <input
                id="mon-degraded"
                className="input"
                type="number"
                min={100}
                required
                value={degradedMs}
                onChange={(e) => setDegradedMs(e.target.value)}
              />
            </div>
          </div>

          <div style={{ marginTop: 14 }}>
            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={isPublic}
                onChange={(e) => setIsPublic(e.target.checked)}
              />
              <span>Show on Public Status Page</span>
            </label>
          </div>

          <div style={{ marginTop: 14 }}>
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', marginBottom: 8 }}>
              <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)', textTransform: 'uppercase' }}>
                Custom Headers (optional)
              </span>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => setHeaders((prev) => [...prev, { key: '', value: '' }])}
              >
                <Plus size={13} />
                Add Header
              </button>
            </div>

            {headers.map((pair, idx) => (
              <div
                key={idx}
                style={{ display: 'flex', gap: 8, marginBottom: 8, alignItems: 'center' }}
              >
                <input
                  className="input"
                  type="text"
                  placeholder="Header Name"
                  aria-label={`Header key ${idx + 1}`}
                  value={pair.key}
                  onChange={(e) =>
                    setHeaders((prev) =>
                      prev.map((item, i) => (i === idx ? { ...item, key: e.target.value } : item)),
                    )
                  }
                />
                <input
                  className="input"
                  type="text"
                  placeholder="Header Value"
                  aria-label={`Header value ${idx + 1}`}
                  value={pair.value}
                  onChange={(e) =>
                    setHeaders((prev) =>
                      prev.map((item, i) => (i === idx ? { ...item, value: e.target.value } : item)),
                    )
                  }
                />
                <button
                  type="button"
                  className="btn btn-sm btn-danger"
                  aria-label={`Remove header ${idx + 1}`}
                  onClick={() => setHeaders((prev) => prev.filter((_, i) => i !== idx))}
                >
                  <Trash2 size={13} />
                </button>
              </div>
            ))}
          </div>

          <div style={{ marginTop: 16, display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={createMutation.isPending}
            >
              {createMutation.isPending ? 'Creating…' : 'Create Monitor'}
            </button>
          </div>
        </form>
      )}

      {isConfigured && (
        <>
          <div className="filters-bar">
            <div className="filter-group">
              <label htmlFor="filter-env">Environment</label>
              <select
                id="filter-env"
                className="select"
                value={envFilter}
                onChange={(e) => setEnvFilter(e.target.value as 'all' | Env)}
              >
                {ENV_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>

            <div className="filter-group">
              <label htmlFor="filter-status">Status</label>
              <select
                id="filter-status"
                className="select"
                value={statusFilter}
                onChange={(e) => setStatusFilter(e.target.value)}
              >
                {STATUS_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>
          </div>

          {monitorsQuery.isError && (
            <div className="alert-error" role="alert" style={{ marginBottom: 16 }}>
              {formatError(monitorsQuery.error)}
            </div>
          )}

          {monitorsQuery.isLoading ? (
            <div className="card">Loading monitors…</div>
          ) : monitors.length === 0 ? (
            <div className="empty-state">
              No monitors match the current filters. Create a monitor to start checking endpoints.
            </div>
          ) : (
            <>
            <div className="card" style={{ marginBottom: 16, display: 'flex', flexWrap: 'wrap', gap: 12 }}>
              {(() => {
                const sum = summarizeMonitors(monitors);
                return (
                  <>
                    <div>
                      <strong>{sum.total}</strong> monitors
                    </div>
                    <div className="badge badge-emerald">{sum.counts.up} up</div>
                    <div className="badge badge-amber">{sum.counts.degraded} degraded</div>
                    <div className="badge badge-rose">{sum.counts.down} down</div>
                    <div className="badge badge-sky">{sum.counts.pending} pending</div>
                    <div className="badge badge-zinc">{sum.counts.paused} paused</div>
                    <div style={{ color: 'var(--text-secondary)', fontSize: 13 }}>
                      Last check: {relativeTime(sum.lastChecked)}
                    </div>
                  </>
                );
              })()}
            </div>

            <div className="table-wrap" style={{ marginBottom: 20 }}>
              <table className="table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th className="hide-mobile">Endpoint</th>
                    <th className="hide-mobile">Env</th>
                    <th className="hide-mobile">Interval</th>
                    <th>Status</th>
                    <th>Actions</th>
                  </tr>
                </thead>
                <tbody>
                  {monitors.map((m) => {
                    const isSelected = m.id === selectedMonitorId;
                    return (
                      <tr key={m.id} className={isSelected ? 'row-selected' : undefined}>
                        <td>
                          <strong>{m.name}</strong>
                        </td>
                        <td
                          className="mono hide-mobile cell-truncate"
                          title={`${m.method} ${m.url}`}
                          style={{ fontSize: 12, color: 'var(--text-secondary)' }}
                        >
                          <span>{m.method}</span> {m.url}
                        </td>
                        <td className="hide-mobile">
                          <span className="badge badge-zinc">{m.environment}</span>
                        </td>
                        <td className="mono hide-mobile">{m.interval_sec}s</td>
                        <td>
                          <span className={`badge ${statusBadgeClass(m.status)}`}>{m.status}</span>
                          <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 4 }}>
                            checked {relativeTime(m.last_checked_at)}
                            {m.status === 'down' && m.consecutive_failures > 0
                              ? ` · ${m.consecutive_failures} failures in a row`
                              : ''}
                          </div>
                        </td>
                        <td>
                          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                            <button
                              type="button"
                              className="btn btn-sm"
                              onClick={() => setSelectedMonitorId(m.id)}
                              aria-pressed={isSelected}
                            >
                              <BarChart3 size={13} />
                              Metrics
                            </button>
                            <button
                              type="button"
                              className="btn btn-sm"
                              disabled={patchMutation.isPending}
                              onClick={() => togglePause(m)}
                            >
                              {m.status === 'paused' ? (
                                <>
                                  <Play size={13} />
                                  Resume
                                </>
                              ) : (
                                <>
                                  <Pause size={13} />
                                  Pause
                                </>
                              )}
                            </button>
                            <button
                              type="button"
                              className="btn btn-sm btn-danger"
                              disabled={deleteMutation.isPending}
                              onClick={() => deleteMutation.mutate(m.id)}
                              aria-label={`Delete ${m.name}`}
                            >
                              <Trash2 size={13} />
                              Delete
                            </button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            </>
          )}

          {selectedMonitorId && (
            <div className="card" data-testid="monitor-metrics-panel">
              <div
                style={{
                  display: 'flex',
                  flexWrap: 'wrap',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 12,
                  marginBottom: 16,
                }}
              >
                <div>
                  <h2 className="card-title" style={{ marginBottom: 2 }}>
                    Metrics — {selectedMonitor?.name ?? selectedMonitorId}
                  </h2>
                  {selectedMonitor && (
                    <span className="mono" style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                      {selectedMonitor.url}
                    </span>
                  )}
                </div>

                <div className="segmented" role="group" aria-label="Metrics window">
                  {WINDOWS.map((w) => (
                    <button
                      key={w}
                      type="button"
                      aria-pressed={metricsWindow === w}
                      onClick={() => setMetricsWindow(w)}
                    >
                      {w}
                    </button>
                  ))}
                </div>
              </div>

              {metricsQuery.isError && (
                <div className="alert-error" role="alert">
                  {formatError(metricsQuery.error)}
                </div>
              )}

              {metricsQuery.isLoading && <div>Loading metrics…</div>}

              {metricsQuery.data && (
                <>
                  <div className="metric-grid" style={{ marginBottom: 18 }}>
                    <div className="metric-card">
                      <div className="metric-label">Uptime</div>
                      <div className="metric-value" style={{ color: 'var(--emerald-text)' }}>
                        {formatPct(metricsQuery.data.uptime_pct)}
                      </div>
                    </div>
                    <div className="metric-card">
                      <div className="metric-label">P50 Latency</div>
                      <div className="metric-value">{formatMs(metricsQuery.data.p50_latency_ms)}</div>
                    </div>
                    <div className="metric-card">
                      <div className="metric-label">P95 Latency</div>
                      <div className="metric-value" style={{ color: 'var(--amber-text)' }}>
                        {formatMs(metricsQuery.data.p95_latency_ms)}
                      </div>
                    </div>
                    <div className="metric-card">
                      <div className="metric-label">P99 Latency</div>
                      <div className="metric-value">{formatMs(metricsQuery.data.p99_latency_ms)}</div>
                    </div>
                    <div className="metric-card">
                      <div className="metric-label">Total Checks</div>
                      <div className="metric-value">{metricsQuery.data.total_checks}</div>
                    </div>
                  </div>

                  <LatencyChart series={metricsQuery.data.series} />
                </>
              )}
            </div>
          )}
        </>
      )}
    </section>
  );
}
