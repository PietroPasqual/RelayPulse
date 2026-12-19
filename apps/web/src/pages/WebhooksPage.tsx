import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Check,
  Copy,
  KeyRound,
  Pause,
  Pencil,
  Play,
  Plus,
  RotateCcw,
  Send,
  Trash2,
  X,
} from 'lucide-react';
import { ApiClient, ApiRequestError } from '../api/client';
import type {
  CreateWebhookInput,
  DeliveryStatus,
  Env,
  PatchWebhookInput,
  WebhookEndpointView,
} from '../api/types';
import { ConfirmButton } from '../components/ConfirmButton';
import { DetailDrawer } from '../components/DetailDrawer';
import { useToast } from '../components/ToastProvider';

interface WebhooksPageProps {
  client: ApiClient;
  isConfigured?: boolean;
}

const EVENT_TYPES = [
  'incident.opened',
  'incident.acknowledged',
  'incident.updated',
  'incident.resolved',
  'monitor.degraded',
  'cert.expiring',
  'webhook.test',
] as const;

const ENV_OPTIONS: Env[] = ['production', 'staging', 'development'];

const DELIVERY_STATUS_OPTIONS: Array<{ value: 'all' | DeliveryStatus; label: string }> = [
  { value: 'all', label: 'All statuses' },
  { value: 'pending', label: 'pending' },
  { value: 'processing', label: 'processing' },
  { value: 'delivered', label: 'delivered' },
  { value: 'retrying', label: 'retrying' },
  { value: 'dead_letter', label: 'dead_letter' },
];

function webhookStatusBadge(status: string): string {
  switch (status) {
    case 'active':
      return 'badge-emerald';
    case 'auto_disabled':
      return 'badge-rose';
    case 'paused':
    default:
      return 'badge-zinc';
  }
}

function deliveryStatusBadge(status: string): string {
  switch (status) {
    case 'delivered':
      return 'badge-emerald';
    case 'retrying':
      return 'badge-amber';
    case 'dead_letter':
      return 'badge-rose';
    case 'pending':
    case 'processing':
      return 'badge-sky';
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

function formatTimestamp(iso: string | null): string {
  if (!iso) return '—';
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

interface SecretRevealState {
  secret: string;
  endpointUrl: string;
  reason: 'created' | 'rotated';
  graceUntil?: string | null;
}

export function WebhooksPage({ client, isConfigured = true }: WebhooksPageProps) {
  const queryClient = useQueryClient();
  const { pushToast } = useToast();

  async function handleCopyJson(label: string, value: unknown) {
    try {
      await navigator.clipboard?.writeText(formatJson(value));
      pushToast(`${label} copied`, 'success');
    } catch {
      pushToast('Could not copy to clipboard', 'error');
    }
  }

  // Endpoint create/edit form state
  const [showCreateForm, setShowCreateForm] = useState(false);
  const [editingWebhookId, setEditingWebhookId] = useState<string | null>(null);
  const [url, setUrl] = useState('');
  const [environment, setEnvironment] = useState<Env>('production');
  const [subscribedEvents, setSubscribedEvents] = useState<string[]>([
    'incident.opened',
    'incident.resolved',
    'webhook.test',
  ]);

  // One-time secret reveal & feedback banners
  const [secretReveal, setSecretReveal] = useState<SecretRevealState | null>(null);
  const [copiedSecret, setCopiedSecret] = useState(false);
  const [infoMessage, setInfoMessage] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  // Delivery Inspector state
  const [statusFilter, setStatusFilter] = useState<string>('all');
  const [eventTypeFilter, setEventTypeFilter] = useState<string>('all');
  const [deliveryCursorStack, setDeliveryCursorStack] = useState<Array<string | undefined>>([
    undefined,
  ]);
  const [selectedDeliveryId, setSelectedDeliveryId] = useState<string | null>(null);

  const currentDeliveryCursor = deliveryCursorStack[deliveryCursorStack.length - 1];

  const webhooksQuery = useQuery({
    queryKey: ['webhooks'],
    queryFn: () => client.getWebhooks(),
    enabled: isConfigured,
    refetchInterval: 30_000,
  });

  const deliveriesQuery = useQuery({
    queryKey: ['deliveries', statusFilter, eventTypeFilter, currentDeliveryCursor],
    queryFn: () =>
      client.getDeliveries({
        status: statusFilter === 'all' ? undefined : statusFilter,
        event_type: eventTypeFilter === 'all' ? undefined : eventTypeFilter,
        cursor: currentDeliveryCursor,
      }),
    enabled: isConfigured,
    refetchInterval: 30_000,
  });

  const deliveryDetailQuery = useQuery({
    queryKey: ['delivery', selectedDeliveryId],
    queryFn: () => client.getDelivery(selectedDeliveryId!),
    enabled: isConfigured && Boolean(selectedDeliveryId),
    refetchInterval: (query) => {
      const st = query.state.data?.status;
      return st === 'pending' || st === 'processing' || st === 'retrying' ? 3000 : false;
    },
  });

  const createWebhookMutation = useMutation({
    mutationFn: (input: CreateWebhookInput) => client.createWebhook(input),
    onSuccess: (created) => {
      setActionError(null);
      setSecretReveal({
        secret: created.secret,
        endpointUrl: created.url,
        reason: 'created',
      });
      setCopiedSecret(false);
      setUrl('');
      setEditingWebhookId(null);
      setShowCreateForm(false);
      void queryClient.invalidateQueries({ queryKey: ['webhooks'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const patchWebhookMutation = useMutation({
    mutationFn: ({ id, ...input }: { id: string } & PatchWebhookInput) =>
      client.patchWebhook(id, input),
    onSuccess: () => {
      setActionError(null);
      if (editingWebhookId) {
        setEditingWebhookId(null);
        setShowCreateForm(false);
        setUrl('');
      }
      void queryClient.invalidateQueries({ queryKey: ['webhooks'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const deleteWebhookMutation = useMutation({
    mutationFn: (id: string) => client.deleteWebhook(id),
    onSuccess: () => {
      setActionError(null);
      void queryClient.invalidateQueries({ queryKey: ['webhooks'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const rotateSecretMutation = useMutation({
    mutationFn: (ep: WebhookEndpointView) => client.rotateWebhookSecret(ep.id),
    onSuccess: (res, ep) => {
      setActionError(null);
      setSecretReveal({
        secret: res.secret,
        endpointUrl: ep.url,
        reason: 'rotated',
        graceUntil: res.secret_grace_until,
      });
      setCopiedSecret(false);
      void queryClient.invalidateQueries({ queryKey: ['webhooks'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const testWebhookMutation = useMutation({
    mutationFn: (ep: WebhookEndpointView) => client.testWebhook(ep.id),
    onSuccess: (res, ep) => {
      setActionError(null);
      setInfoMessage(`Sent webhook.test to ${ep.url} (delivery ${res.delivery_id}).`);
      setSelectedDeliveryId(res.delivery_id);
      void queryClient.invalidateQueries({ queryKey: ['deliveries'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const replayDeliveryMutation = useMutation({
    mutationFn: (deliveryId: string) => client.replayDelivery(deliveryId),
    onSuccess: (replayed) => {
      setActionError(null);
      setInfoMessage(`Enqueued replay delivery ${replayed.id}.`);
      setSelectedDeliveryId(replayed.id);
      void queryClient.invalidateQueries({ queryKey: ['deliveries'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  const bulkReplayMutation = useMutation({
    mutationFn: () =>
      client.bulkReplayDeliveries({
        event_type: eventTypeFilter === 'all' ? undefined : eventTypeFilter,
      }),
    onSuccess: (res) => {
      setActionError(null);
      setInfoMessage(`Bulk replay enqueued ${res.enqueued_count} dead-letter deliveries.`);
      void queryClient.invalidateQueries({ queryKey: ['deliveries'] });
    },
    onError: (err) => setActionError(formatError(err)),
  });

  function toggleEvent(eventName: string) {
    setSubscribedEvents((prev) =>
      prev.includes(eventName) ? prev.filter((e) => e !== eventName) : [...prev, eventName],
    );
  }

  function startEditWebhook(ep: WebhookEndpointView) {
    setEditingWebhookId(ep.id);
    setUrl(ep.url);
    setEnvironment(ep.environment as Env);
    setSubscribedEvents(ep.subscribed_events);
    setShowCreateForm(true);
    setActionError(null);
  }

  function handleCreateSubmit(e: FormEvent) {
    e.preventDefault();
    if (!url.trim() || subscribedEvents.length === 0) return;
    if (editingWebhookId) {
      patchWebhookMutation.mutate({
        id: editingWebhookId,
        url: url.trim(),
        subscribed_events: subscribedEvents,
      });
    } else {
      createWebhookMutation.mutate({
        environment,
        url: url.trim(),
        subscribed_events: subscribedEvents,
      });
    }
  }

  async function handleCopySecret() {
    if (!secretReveal) return;
    try {
      await navigator.clipboard?.writeText(secretReveal.secret);
      setCopiedSecret(true);
    } catch {
      // Clipboard API may be unavailable in test/non-HTTPS environments
    }
  }

  const webhooks = webhooksQuery.data?.items ?? [];
  const deliveries = deliveriesQuery.data?.items ?? [];
  const nextDeliveryCursor = deliveriesQuery.data?.next_cursor ?? null;
  const deliveryDetail = deliveryDetailQuery.data ?? null;

  return (
    <section aria-label="Webhooks & Inspector">
      <div className="page-header">
        <div>
          <h1 className="page-title">Webhooks &amp; Inspector</h1>
          <p className="page-subtitle">
            Signed event endpoints, delivery attempts, and single or bulk replay.
          </p>
        </div>
        {isConfigured && (
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => {
              setEditingWebhookId(null);
              setShowCreateForm((prev) => !prev);
            }}
          >
            {showCreateForm ? <X size={15} /> : <Plus size={15} />}
            {showCreateForm ? 'Cancel' : 'New Webhook'}
          </button>
        )}
      </div>

      {!isConfigured && (
        <div className="empty-state">
          Sign in and select an organization (or enable Demo Mode) to manage webhooks and inspect deliveries.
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
            <div
              className="banner-info"
              role="status"
              style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}
            >
              <span>{infoMessage}</span>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => setInfoMessage(null)}
                aria-label="Dismiss notice"
              >
                <X size={13} />
              </button>
            </div>
          )}

          {secretReveal && (
            <div className="banner-secret" role="status" aria-label="Signing Secret">
              <div
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  gap: 10,
                }}
              >
                <strong style={{ color: 'var(--emerald-text)' }}>
                  {secretReveal.reason === 'created'
                    ? 'Webhook Endpoint Created — One-Time Signing Secret'
                    : 'Secret Rotated — New One-Time Signing Secret'}
                </strong>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => setSecretReveal(null)}
                  aria-label="Dismiss secret"
                >
                  <X size={13} />
                </button>
              </div>
              <div style={{ fontSize: 12.5, color: 'var(--text-secondary)' }}>
                Copy this HMAC secret for <code className="mono">{secretReveal.endpointUrl}</code>{' '}
                now — it will not be shown again.
                {secretReveal.graceUntil && (
                  <> Previous secret remains valid until {formatTimestamp(secretReveal.graceUntil)}.</>
                )}
              </div>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                <code
                  className="mono"
                  data-testid="webhook-secret-value"
                  style={{
                    padding: '6px 10px',
                    borderRadius: 'var(--radius-sm)',
                    background: 'var(--bg-input)',
                    border: '1px solid var(--emerald-border)',
                    color: 'var(--text-primary)',
                    fontSize: 13,
                  }}
                >
                  {secretReveal.secret}
                </code>
                <button type="button" className="btn btn-sm" onClick={handleCopySecret}>
                  {copiedSecret ? <Check size={13} /> : <Copy size={13} />}
                  {copiedSecret ? 'Copied' : 'Copy Secret'}
                </button>
              </div>
            </div>
          )}

          {showCreateForm && (
            <form className="card" onSubmit={handleCreateSubmit} aria-label="Create Webhook Form">
              <p className="card-title">
                {editingWebhookId ? 'Edit Webhook Endpoint' : 'Create Webhook Endpoint'}
              </p>
              <div className="form-grid">
                <div className="field" style={{ gridColumn: 'span 2' }}>
                  <label htmlFor="webhook-url">Endpoint URL</label>
                  <input
                    id="webhook-url"
                    className="input"
                    type="url"
                    placeholder="https://example.com/webhooks/relaypulse"
                    value={url}
                    onChange={(e) => setUrl(e.target.value)}
                    required
                  />
                </div>
                <div className="field">
                  <label htmlFor="webhook-env">Environment</label>
                  <select
                    id="webhook-env"
                    className="select"
                    value={environment}
                    disabled={Boolean(editingWebhookId)}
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
                <label>Subscribed Events</label>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 12 }}>
                  {EVENT_TYPES.map((evt) => (
                    <label key={evt} className="checkbox-row">
                      <input
                        type="checkbox"
                        checked={subscribedEvents.includes(evt)}
                        onChange={() => toggleEvent(evt)}
                      />
                      <code className="mono">{evt}</code>
                    </label>
                  ))}
                </div>
              </div>

              <div style={{ marginTop: 14, display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={
                    createWebhookMutation.isPending ||
                    patchWebhookMutation.isPending ||
                    !url.trim() ||
                    subscribedEvents.length === 0
                  }
                >
                  {editingWebhookId
                    ? patchWebhookMutation.isPending
                      ? 'Saving…'
                      : 'Save Changes'
                    : createWebhookMutation.isPending
                      ? 'Creating…'
                      : 'Create Endpoint'}
                </button>
              </div>
            </form>
          )}

          {/* Webhook Endpoints Table */}
          <div className="card">
            <p className="card-title">Webhook Endpoints</p>
            {webhooksQuery.isLoading && (
              <div className="empty-state">Loading webhook endpoints…</div>
            )}
            {webhooksQuery.isError && (
              <div className="alert-error">{formatError(webhooksQuery.error)}</div>
            )}
            {!webhooksQuery.isLoading && !webhooksQuery.isError && webhooks.length === 0 && (
              <div className="empty-state">No webhook endpoints configured yet.</div>
            )}
            {webhooks.length > 0 && (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>Endpoint</th>
                      <th className="hide-mobile">Env</th>
                      <th>Status</th>
                      <th className="hide-mobile">Subscribed Events</th>
                      <th className="hide-mobile">DLQ</th>
                      <th>Actions</th>
                    </tr>
                  </thead>
                  <tbody>
                    {webhooks.map((ep) => {
                      const canEnable = ep.status === 'paused' || ep.status === 'auto_disabled';
                      return (
                        <tr key={ep.id}>
                          <td title={ep.url}>
                            <code className="mono cell-truncate" style={{ display: 'block' }}>
                              {ep.url}
                            </code>
                          </td>
                          <td className="hide-mobile">
                            <code className="mono">{ep.environment}</code>
                          </td>
                          <td>
                            <span className={`badge ${webhookStatusBadge(ep.status)}`}>
                              {ep.status}
                            </span>
                          </td>
                          <td className="hide-mobile">
                            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4 }}>
                              {ep.subscribed_events.map((evt) => (
                                <span key={evt} className="badge badge-zinc">
                                  {evt}
                                </span>
                              ))}
                            </div>
                          </td>
                          <td className="mono hide-mobile">{ep.consecutive_dlq_count}</td>
                          <td>
                            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                              <button
                                type="button"
                                className="btn btn-sm"
                                onClick={() => testWebhookMutation.mutate(ep)}
                                disabled={testWebhookMutation.isPending}
                                title="Send webhook.test event"
                              >
                                <Send size={12} />
                                Test
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                onClick={() => rotateSecretMutation.mutate(ep)}
                                disabled={rotateSecretMutation.isPending}
                                title="Rotate signing secret"
                              >
                                <KeyRound size={12} />
                                Rotate Secret
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                onClick={() =>
                                  patchWebhookMutation.mutate({
                                    id: ep.id,
                                    status: canEnable ? 'active' : 'paused',
                                  })
                                }
                                disabled={patchWebhookMutation.isPending}
                              >
                                {canEnable ? <Play size={12} /> : <Pause size={12} />}
                                {ep.status === 'auto_disabled'
                                  ? 'Re-enable'
                                  : canEnable
                                    ? 'Enable'
                                    : 'Pause'}
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                onClick={() => startEditWebhook(ep)}
                              >
                                <Pencil size={12} />
                                Edit
                              </button>
                              <ConfirmButton
                                disabled={deleteWebhookMutation.isPending}
                                onConfirm={() => deleteWebhookMutation.mutate(ep.id)}
                                ariaLabel={`Delete ${ep.url}`}
                              >
                                <Trash2 size={12} />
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
            )}
          </div>

          {/* Delivery Inspector Section */}
          <div className="card">
            <div className="page-header" style={{ marginBottom: 14 }}>
              <div>
                <p className="card-title" style={{ marginBottom: 4 }}>
                  Delivery Inspector
                </p>
                <p className="page-subtitle" style={{ margin: 0 }}>
                  Inspect delivery attempts, masked request headers, response previews, and replay
                  failures.
                </p>
              </div>
              <button
                type="button"
                className="btn"
                onClick={() => bulkReplayMutation.mutate()}
                disabled={bulkReplayMutation.isPending}
              >
                <RotateCcw size={14} />
                {bulkReplayMutation.isPending ? 'Replaying…' : 'Bulk Replay Dead-Letter'}
              </button>
            </div>

            <div className="filters-bar">
              <div className="filter-group">
                <label htmlFor="delivery-status-filter">Status</label>
                <select
                  id="delivery-status-filter"
                  className="select"
                  value={statusFilter}
                  onChange={(e) => {
                    setStatusFilter(e.target.value);
                    setDeliveryCursorStack([undefined]);
                  }}
                >
                  {DELIVERY_STATUS_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>

              <div className="filter-group">
                <label htmlFor="delivery-event-filter">Event Type</label>
                <select
                  id="delivery-event-filter"
                  className="select"
                  value={eventTypeFilter}
                  onChange={(e) => {
                    setEventTypeFilter(e.target.value);
                    setDeliveryCursorStack([undefined]);
                  }}
                >
                  <option value="all">All events</option>
                  {EVENT_TYPES.map((evt) => (
                    <option key={evt} value={evt}>
                      {evt}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            {deliveriesQuery.isLoading && <div className="empty-state">Loading deliveries…</div>}
            {deliveriesQuery.isError && (
              <div className="alert-error">{formatError(deliveriesQuery.error)}</div>
            )}

            {!deliveriesQuery.isLoading && !deliveriesQuery.isError && (
              <div className="split-layout">
                <div>
                  {deliveries.length === 0 ? (
                    <div className="empty-state">
                      No deliveries match the current filters.
                    </div>
                  ) : (
                    <>
                    <div className="table-wrap">
                      <table className="table">
                        <thead>
                          <tr>
                            <th>Status</th>
                            <th>Event</th>
                            <th className="hide-mobile">Attempts</th>
                            <th className="hide-mobile">HTTP</th>
                            <th className="hide-mobile">Latency</th>
                            <th></th>
                          </tr>
                        </thead>
                        <tbody>
                          {deliveries.map((del) => {
                            const isSelected = del.id === selectedDeliveryId;
                            return (
                              <tr
                                key={del.id}
                                className={isSelected ? 'row-selected' : undefined}
                              >
                                <td>
                                  <div style={{ display: 'flex', alignItems: 'center', flexWrap: 'wrap', gap: 4 }}>
                                    <span className={`badge ${deliveryStatusBadge(del.status)}`}>
                                      {del.status}
                                    </span>
                                    {del.is_replay && (
                                      <span className="badge badge-sky">replay</span>
                                    )}
                                  </div>
                                </td>
                                <td>
                                  <div
                                    className="mono cell-truncate"
                                    title={del.event_type}
                                    style={{ fontSize: 12 }}
                                  >
                                    {del.event_type}
                                  </div>
                                  <div
                                    className="mono cell-truncate"
                                    title={del.endpoint_url}
                                    style={{ fontSize: 11, color: 'var(--text-muted)' }}
                                  >
                                    {del.endpoint_url}
                                  </div>
                                </td>
                                <td className="mono hide-mobile">{del.attempt_count}</td>
                                <td className="mono hide-mobile">{del.last_http_status ?? '—'}</td>
                                <td className="mono hide-mobile">{formatMs(del.last_latency_ms)}</td>
                                <td>
                                  <button
                                    type="button"
                                    className="btn btn-sm"
                                    onClick={() => setSelectedDeliveryId(del.id)}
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
                    {(deliveryCursorStack.length > 1 || nextDeliveryCursor) && (
                      <div style={{ display: 'flex', justifyContent: 'space-between', marginTop: 12, gap: 8 }}>
                        <button
                          type="button"
                          className="btn btn-sm"
                          disabled={deliveryCursorStack.length <= 1}
                          onClick={() => setDeliveryCursorStack((prev) => prev.slice(0, -1))}
                        >
                          Previous
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm"
                          disabled={!nextDeliveryCursor}
                          onClick={() => {
                            if (nextDeliveryCursor) {
                              setDeliveryCursorStack((prev) => [...prev, nextDeliveryCursor]);
                            }
                          }}
                        >
                          Next
                        </button>
                      </div>
                    )}
                    </>
                  )}
                </div>

              </div>
            )}
          </div>

          <DetailDrawer
            open={Boolean(selectedDeliveryId)}
            title={deliveryDetail ? deliveryDetail.event_type : 'Delivery details'}
            badge={
              deliveryDetail && (
                <span
                  className={`badge ${deliveryStatusBadge(deliveryDetail.status)}${
                    deliveryDetail.status === 'pending' ||
                    deliveryDetail.status === 'processing' ||
                    deliveryDetail.status === 'retrying'
                      ? ' pulse'
                      : ''
                  }`}
                >
                  {deliveryDetail.status}
                </span>
              )
            }
            headerActions={
              deliveryDetail ? (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  onClick={() => replayDeliveryMutation.mutate(deliveryDetail.id)}
                  disabled={replayDeliveryMutation.isPending}
                >
                  <RotateCcw size={13} />
                  {replayDeliveryMutation.isPending ? 'Replaying…' : 'Replay Delivery'}
                </button>
              ) : undefined
            }
            onClose={() => setSelectedDeliveryId(null)}
          >
            {deliveryDetailQuery.isLoading && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                <div className="skeleton" style={{ height: 60 }} />
                <div className="skeleton" style={{ height: 120 }} />
              </div>
            )}

            {deliveryDetailQuery.isError && (
              <div className="alert-error">{formatError(deliveryDetailQuery.error)}</div>
            )}

            {deliveryDetail && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
                <div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    {deliveryDetail.is_replay && <span className="badge badge-sky">replay</span>}
                    {deliveryDetail.last_http_status !== null && (
                      <span className="badge badge-zinc">
                        HTTP {deliveryDetail.last_http_status}
                      </span>
                    )}
                    <span className="mono" style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                      {formatMs(deliveryDetail.last_latency_ms)}
                    </span>
                  </div>
                  <div
                    className="mono"
                    style={{ fontSize: 11, color: 'var(--text-muted)', marginTop: 6, wordBreak: 'break-all' }}
                  >
                    ID: {deliveryDetail.id}
                    {deliveryDetail.replayed_from_id && (
                      <> · Replayed from {deliveryDetail.replayed_from_id}</>
                    )}
                  </div>
                </div>

                <div>
                  <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6 }}>
                    <p className="card-title" style={{ margin: 0 }}>
                      Event Payload
                    </p>
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => void handleCopyJson('Payload', deliveryDetail.event.payload)}
                    >
                      <Copy size={12} />
                      Copy JSON
                    </button>
                  </div>
                  <pre className="code-block">{formatJson(deliveryDetail.event.payload)}</pre>
                </div>

                <div>
                  <p className="card-title" style={{ marginBottom: 8 }}>
                    Attempts ({deliveryDetail.attempts.length})
                  </p>
                  {deliveryDetail.attempts.length === 0 ? (
                    <div className="empty-state">No delivery attempts recorded yet.</div>
                  ) : (
                    <div className="timeline">
                      {deliveryDetail.attempts.map((attempt) => (
                        <div key={attempt.id} className="timeline-item">
                          <div
                            style={{
                              display: 'flex',
                              justifyContent: 'space-between',
                              alignItems: 'center',
                              gap: 8,
                              marginBottom: 8,
                              flexWrap: 'wrap',
                            }}
                          >
                            <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                              <strong className="mono">Attempt #{attempt.attempt_number}</strong>
                              {attempt.response_status !== null && (
                                <span
                                  className={`badge ${
                                    attempt.response_status >= 200 && attempt.response_status < 300
                                      ? 'badge-emerald'
                                      : 'badge-rose'
                                  }`}
                                >
                                  HTTP {attempt.response_status}
                                </span>
                              )}
                              <span className="mono" style={{ fontSize: 12 }}>
                                {formatMs(attempt.latency_ms)}
                              </span>
                            </div>
                            <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                              {formatTimestamp(attempt.attempted_at)}
                            </span>
                          </div>

                          {attempt.error_reason && (
                            <div
                              className="alert-error"
                              style={{ marginBottom: 8, padding: '8px 10px', fontSize: 12 }}
                            >
                              {attempt.error_reason}
                            </div>
                          )}

                          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                            <div>
                              <div
                                className="mono"
                                style={{ fontSize: 11, color: 'var(--text-muted)', marginBottom: 4 }}
                              >
                                Request Headers
                              </div>
                              <pre className="code-block">{formatJson(attempt.request_headers)}</pre>
                            </div>

                            {attempt.response_headers && (
                              <div>
                                <div
                                  className="mono"
                                  style={{ fontSize: 11, color: 'var(--text-muted)', marginBottom: 4 }}
                                >
                                  Response Headers
                                </div>
                                <pre className="code-block">
                                  {formatJson(attempt.response_headers)}
                                </pre>
                              </div>
                            )}

                            {attempt.response_body_preview !== null && (
                              <div>
                                <div
                                  style={{
                                    display: 'flex',
                                    justifyContent: 'space-between',
                                    alignItems: 'center',
                                    marginBottom: 4,
                                  }}
                                >
                                  <span
                                    className="mono"
                                    style={{ fontSize: 11, color: 'var(--text-muted)' }}
                                  >
                                    Response Body Preview
                                  </span>
                                  <button
                                    type="button"
                                    className="btn btn-sm"
                                    onClick={() =>
                                      void handleCopyJson(
                                        'Response body',
                                        attempt.response_body_preview,
                                      )
                                    }
                                    style={{ padding: '2px 7px', fontSize: 11 }}
                                  >
                                    <Copy size={11} />
                                    Copy
                                  </button>
                                </div>
                                <pre className="code-block">
                                  {attempt.response_body_preview || '(empty)'}
                                </pre>
                              </div>
                            )}
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              </div>
            )}
          </DetailDrawer>
        </div>
      )}
    </section>
  );
}
