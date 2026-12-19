import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { BarChart3, Pause, Pencil, Play, Plus, Trash2, X } from 'lucide-react';
import { ApiClient, ApiRequestError } from '../api/client';
import type {
  CreateMonitorInput,
  Env,
  MetricsWindow,
  MonitorView,
  PatchMonitorInput,
} from '../api/types';
import { ConfirmButton } from '../components/ConfirmButton';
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
  const [cursorStack, setCursorStack] = useState<Array<string | undefined>>([undefined]);
  const [selectedMonitorId, setSelectedMonitorId] = useState<string | null>(null);
  const [metricsWindow, setMetricsWindow] = useState<MetricsWindow>('24h');
  const [showCreateForm, setShowCreateForm] = useState(false);
  const [editingMonitorId, setEditingMonitorId] = useState<string | null>(null);
  const [showAdvanced, setShowAdvanced] = useState(false);

  // Create/edit form state
  const [name, setName] = useState('');
  const [url, setUrl] = useState('');
  const [environment, setEnvironment] = useState<Env>('production');
  const [method, setMethod] = useState('GET');
  const [intervalSec, setIntervalSec] = useState('60');
  const [degradedMs, setDegradedMs] = useState('1500');
  const [timeoutMs, setTimeoutMs] = useState('');
  const [expectedStatusMin, setExpectedStatusMin] = useState('');
  const [expectedStatusMax, setExpectedStatusMax] = useState('');
  const [expectBodyContains, setExpectBodyContains] = useState('');
  const [expectJsonPointer, setExpectJsonPointer] = useState('');
  const [expectJsonValue, setExpectJsonValue] = useState('');
  const [requestBody, setRequestBody] = useState('');
  const [failureThreshold, setFailureThreshold] = useState('');
  const [recoveryThreshold, setRecoveryThreshold] = useState('');
  const [degradedThreshold, setDegradedThreshold] = useState('');
  const [isPublic, setIsPublic] = useState(true);
  const [headers, setHeaders] = useState<HeaderPair[]>([]);
  const [actionError, setActionError] = useState<string | null>(null);

  const currentCursor = cursorStack[cursorStack.length - 1];

  const resetForm = () => {
    setEditingMonitorId(null);
    setName('');
    setUrl('');
    setEnvironment('production');
    setMethod('GET');
    setIntervalSec('60');
    setDegradedMs('1500');
    setTimeoutMs('');
    setExpectedStatusMin('');
    setExpectedStatusMax('');
    setExpectBodyContains('');
    setExpectJsonPointer('');
    setExpectJsonValue('');
    setRequestBody('');
    setFailureThreshold('');
    setRecoveryThreshold('');
    setDegradedThreshold('');
    setIsPublic(true);
    setHeaders([]);
    setShowAdvanced(false);
  };

  const startEditMonitor = (m: MonitorView) => {
    setEditingMonitorId(m.id);
    setName(m.name);
    setUrl(m.url);
    setEnvironment(m.environment as Env);
    setMethod(m.method);
    setIntervalSec(String(m.interval_sec));
    setDegradedMs(String(m.degraded_ms));
    setTimeoutMs(String(m.timeout_ms));
    setExpectedStatusMin(String(m.expected_status_min));
    setExpectedStatusMax(String(m.expected_status_max));
    setExpectBodyContains(m.expect_body_contains ?? '');
    setExpectJsonPointer(m.expect_json_pointer ?? '');
    setExpectJsonValue(m.expect_json_value ?? '');
    setRequestBody(m.body ?? '');
    setFailureThreshold(String(m.failure_threshold));
    setRecoveryThreshold(String(m.recovery_threshold));
    setDegradedThreshold(String(m.degraded_threshold));
    setIsPublic(m.is_public);
    setHeaders([]);
    setShowCreateForm(true);
    setActionError(null);
  };

  const monitorsQuery = useQuery({
    queryKey: ['monitors', envFilter, statusFilter, currentCursor],
    queryFn: () =>
      client.getMonitors({
        env: envFilter === 'all' ? undefined : envFilter,
        status: statusFilter === 'all' ? undefined : statusFilter,
        cursor: currentCursor,
      }),
    enabled: isConfigured,
    refetchInterval: 30_000,
  });

  const monitors = monitorsQuery.data?.items ?? [];
  const nextCursor = monitorsQuery.data?.next_cursor ?? null;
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
      resetForm();
      setShowCreateForm(false);
      setSelectedMonitorId(created.id);
      void queryClient.invalidateQueries({ queryKey: ['monitors'] });
    },
    onError: (err) => {
      setActionError(formatError(err));
    },
  });

  const patchMutation = useMutation({
    mutationFn: ({ id, ...input }: { id: string } & PatchMonitorInput) =>
      client.patchMonitor(id, input),
    onSuccess: () => {
      setActionError(null);
      if (editingMonitorId) {
        resetForm();
        setShowCreateForm(false);
      }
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

  const optionalNum = (raw: string): number | undefined => {
    const trimmed = raw.trim();
    if (!trimmed) return undefined;
    const n = Number(trimmed);
    return Number.isFinite(n) ? n : undefined;
  };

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

    const common = {
      name: name.trim(),
      url: url.trim(),
      method,
      interval_sec: Number(intervalSec) || 60,
      degraded_ms: Number(degradedMs) || 1500,
      is_public: isPublic,
      ...(optionalNum(timeoutMs) !== undefined ? { timeout_ms: optionalNum(timeoutMs) } : {}),
      ...(optionalNum(expectedStatusMin) !== undefined
        ? { expected_status_min: optionalNum(expectedStatusMin) }
        : {}),
      ...(optionalNum(expectedStatusMax) !== undefined
        ? { expected_status_max: optionalNum(expectedStatusMax) }
        : {}),
      ...(expectBodyContains.trim() ? { expect_body_contains: expectBodyContains.trim() } : {}),
      ...(expectJsonPointer.trim() ? { expect_json_pointer: expectJsonPointer.trim() } : {}),
      ...(expectJsonValue.trim() ? { expect_json_value: expectJsonValue.trim() } : {}),
      ...(requestBody.trim() ? { body: requestBody } : {}),
      ...(optionalNum(failureThreshold) !== undefined
        ? { failure_threshold: optionalNum(failureThreshold) }
        : {}),
      ...(optionalNum(recoveryThreshold) !== undefined
        ? { recovery_threshold: optionalNum(recoveryThreshold) }
        : {}),
      ...(optionalNum(degradedThreshold) !== undefined
        ? { degraded_threshold: optionalNum(degradedThreshold) }
        : {}),
      ...(Object.keys(headerMap).length > 0 ? { headers: headerMap } : {}),
    };

    if (editingMonitorId) {
      patchMutation.mutate({ id: editingMonitorId, ...common });
    } else {
      createMutation.mutate({ ...common, environment });
    }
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
        {isConfigured && (
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => {
              setActionError(null);
              if (showCreateForm) {
                resetForm();
                setShowCreateForm(false);
              } else {
                resetForm();
                setShowCreateForm(true);
              }
            }}
          >
            {showCreateForm ? <X size={15} /> : <Plus size={15} />}
            {showCreateForm ? 'Cancel' : 'New Monitor'}
          </button>
        )}
      </div>

      {!isConfigured && (
        <div className="card" style={{ marginBottom: 16 }}>
          <p style={{ margin: 0, color: 'var(--text-secondary)' }}>
            Sign in and select an organization (or enable Demo Mode) to inspect and manage monitors.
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
          <h2 className="card-title">{editingMonitorId ? 'Edit Monitor' : 'Create Monitor'}</h2>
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
                disabled={Boolean(editingMonitorId)}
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

          <div style={{ marginTop: 14 }}>
            <button
              type="button"
              className="btn btn-sm"
              aria-expanded={showAdvanced}
              onClick={() => setShowAdvanced((v) => !v)}
            >
              {showAdvanced ? 'Hide Advanced settings' : 'Advanced settings'}
            </button>

            {showAdvanced && (
              <div className="form-grid" style={{ marginTop: 12 }}>
                <div className="field">
                  <label htmlFor="mon-timeout">Timeout (ms)</label>
                  <input
                    id="mon-timeout"
                    className="input"
                    type="number"
                    min={500}
                    placeholder="5000"
                    value={timeoutMs}
                    onChange={(e) => setTimeoutMs(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label htmlFor="mon-status-min">Expected Status Min</label>
                  <input
                    id="mon-status-min"
                    className="input"
                    type="number"
                    min={100}
                    max={599}
                    placeholder="200"
                    value={expectedStatusMin}
                    onChange={(e) => setExpectedStatusMin(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label htmlFor="mon-status-max">Expected Status Max</label>
                  <input
                    id="mon-status-max"
                    className="input"
                    type="number"
                    min={100}
                    max={599}
                    placeholder="299"
                    value={expectedStatusMax}
                    onChange={(e) => setExpectedStatusMax(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label htmlFor="mon-failure-threshold">Failure Threshold</label>
                  <input
                    id="mon-failure-threshold"
                    className="input"
                    type="number"
                    min={1}
                    placeholder="2"
                    value={failureThreshold}
                    onChange={(e) => setFailureThreshold(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label htmlFor="mon-recovery-threshold">Recovery Threshold</label>
                  <input
                    id="mon-recovery-threshold"
                    className="input"
                    type="number"
                    min={1}
                    placeholder="2"
                    value={recoveryThreshold}
                    onChange={(e) => setRecoveryThreshold(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label htmlFor="mon-degraded-threshold">Degraded Threshold (checks)</label>
                  <input
                    id="mon-degraded-threshold"
                    className="input"
                    type="number"
                    min={1}
                    placeholder="2"
                    value={degradedThreshold}
                    onChange={(e) => setDegradedThreshold(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label htmlFor="mon-expect-body">Expect Body Contains</label>
                  <input
                    id="mon-expect-body"
                    className="input"
                    type="text"
                    placeholder="ok"
                    value={expectBodyContains}
                    onChange={(e) => setExpectBodyContains(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label htmlFor="mon-expect-json-ptr">Expect JSON Pointer</label>
                  <input
                    id="mon-expect-json-ptr"
                    className="input"
                    type="text"
                    placeholder="/status"
                    value={expectJsonPointer}
                    onChange={(e) => setExpectJsonPointer(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label htmlFor="mon-expect-json-val">Expect JSON Value</label>
                  <input
                    id="mon-expect-json-val"
                    className="input"
                    type="text"
                    placeholder="healthy"
                    value={expectJsonValue}
                    onChange={(e) => setExpectJsonValue(e.target.value)}
                  />
                </div>
                <div className="field" style={{ gridColumn: '1 / -1' }}>
                  <label htmlFor="mon-body">Request Body (optional)</label>
                  <textarea
                    id="mon-body"
                    className="input"
                    rows={3}
                    placeholder='{"ping":true}'
                    value={requestBody}
                    onChange={(e) => setRequestBody(e.target.value)}
                  />
                </div>
              </div>
            )}
          </div>

          <div style={{ marginTop: 16, display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={createMutation.isPending || patchMutation.isPending}
            >
              {editingMonitorId
                ? patchMutation.isPending
                  ? 'Saving…'
                  : 'Save Changes'
                : createMutation.isPending
                  ? 'Creating…'
                  : 'Create Monitor'}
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
                onChange={(e) => {
                  setEnvFilter(e.target.value as 'all' | Env);
                  setCursorStack([undefined]);
                }}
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
                              className="btn btn-sm"
                              onClick={() => startEditMonitor(m)}
                            >
                              <Pencil size={13} />
                              Edit
                            </button>
                            <ConfirmButton
                              disabled={deleteMutation.isPending}
                              onConfirm={() => deleteMutation.mutate(m.id)}
                              ariaLabel={`Delete ${m.name}`}
                            >
                              <Trash2 size={13} />
                              Delete
                            </ConfirmButton>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            {(cursorStack.length > 1 || nextCursor) && (
              <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 20, gap: 8 }}>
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

                  <LatencyChart
                    series={metricsQuery.data.series}
                    degradedThresholdMs={selectedMonitor?.degraded_ms}
                  />
                </>
              )}
            </div>
          )}
        </>
      )}
    </section>
  );
}
