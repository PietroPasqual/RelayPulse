import { useState, type FormEvent } from 'react';
import { useMutation } from '@tanstack/react-query';
import { Check, Copy, Play, RefreshCw } from 'lucide-react';
import { ApiClient, ApiRequestError } from '../api/client';
import type { ChaosMode, DemoReceiverResult } from '../api/types';

interface ChaosPageProps {
  client: ApiClient;
  baseUrl?: string;
}

interface ModeInfo {
  mode: ChaosMode;
  title: string;
  badgeClass: string;
  expectedStatus: string;
  description: string;
}

const CHAOS_MODES: ModeInfo[] = [
  {
    mode: 'healthy',
    title: 'healthy',
    badgeClass: 'badge-emerald',
    expectedStatus: '200 OK',
    description:
      '~80ms latency, returns 200 OK. Pass optional ?secret=... to validate X-RelayPulse-Signature HMAC headers (returns 401 if invalid).',
  },
  {
    mode: 'flaky',
    title: 'flaky',
    badgeClass: 'badge-amber',
    expectedStatus: '503 × 2 → 200',
    description:
      'Tracks X-Chaos-Key (or X-RelayPulse-Delivery-Id) in memory. First 2 attempts return 503 Service Unavailable; 3rd+ attempt returns 200 OK.',
  },
  {
    mode: 'slow',
    title: 'slow',
    badgeClass: 'badge-sky',
    expectedStatus: '200 OK (~2.5s)',
    description:
      'Simulates a 2.5 second upstream delay before returning 200 OK — ideal for testing monitor degraded_ms thresholds.',
  },
  {
    mode: 'down',
    title: 'down',
    badgeClass: 'badge-rose',
    expectedStatus: '500 Error',
    description:
      'Immediately returns HTTP 500 Internal Server Error to exercise failure thresholds, incident opening, and webhook dead-lettering.',
  },
];

interface HistoryEntry extends DemoReceiverResult {
  id: number;
  mode: ChaosMode;
  method: 'GET' | 'POST';
  chaosKey?: string;
  timestamp: string;
}

function statusBadgeClass(status: number): string {
  if (status >= 200 && status < 300) return 'badge-emerald';
  if (status === 503) return 'badge-amber';
  return 'badge-rose';
}

function formatError(err: unknown): string {
  if (err instanceof ApiRequestError) {
    return `${err.problem.title} (${err.status}): ${err.problem.detail}`;
  }
  if (err instanceof Error) return err.message;
  return 'Request failed.';
}

interface ScenarioStep {
  stage: string;
  badge: string;
  badgeClass: string;
  detail: string;
}

type ScenarioId = 'flaky_e2e' | 'antiflap' | 'ssrf';

const SCENARIOS: Record<ScenarioId, { label: string; summary: string; steps: ScenarioStep[] }> = {
  flaky_e2e: {
    label: 'Run Full /flaky E2E Pipeline',
    summary: 'Anti-flapping → Incident Opened → Webhook Backoff × 2 → 200 OK → Recovery & MTTR → Audit Log',
    steps: [
      { stage: '1. Check #1 → 503', badge: 'soft_fail', badgeClass: 'badge-amber', detail: 'consecutive_failures = 1 (< threshold 2). No incident opened yet.' },
      { stage: '2. Check #2 → 503', badge: 'incident.opened', badgeClass: 'badge-rose', detail: 'Monitor → DOWN. Incident opened (root_cause: HTTP 503) & fanned out to active webhooks.' },
      { stage: '3. Webhook Attempt #1 → 503', badge: 'retrying', badgeClass: 'badge-amber', detail: 'Signed with X-RelayPulse-Signature (HMAC-SHA256). Scheduled retry in 10s ± 20% jitter.' },
      { stage: '4. Webhook Attempt #2 → 503', badge: 'retrying', badgeClass: 'badge-amber', detail: 'Exponential backoff escalated to 30s ± 20% jitter.' },
      { stage: '5. Webhook Attempt #3 → 200', badge: 'delivered', badgeClass: 'badge-emerald', detail: 'HMAC signature verified; response body preview capped at 64 KB; DLQ counter reset.' },
      { stage: '6. Recovery (200 × 2)', badge: 'incident.resolved', badgeClass: 'badge-emerald', detail: 'recovery_threshold = 2 met → Incident resolved, MTTR computed, append-only audit_logs written.' },
    ],
  },
  antiflap: {
    label: 'Test Anti-Flapping (UP → FAIL → UP)',
    summary: 'Single transient packet loss never triggers false-positive alerts',
    steps: [
      { stage: '1. Check #1 → Timeout', badge: 'soft_fail', badgeClass: 'badge-amber', detail: 'consecutive_failures = 1 (< 2). Status stays UP; recorded in check_results.' },
      { stage: '2. Check #2 → 200 OK (92 ms)', badge: 'up', badgeClass: 'badge-emerald', detail: 'consecutive_failures reset to 0. 0 incidents opened, 0 noisy alerts sent.' },
    ],
  },
  ssrf: {
    label: 'Test SSRF Guard & DNS Pinning',
    summary: 'Blocks private CIDRs, obfuscated IP literals, and 3xx redirects before connecting',
    steps: [
      { stage: '1. Parse http://169.254.169.254/latest/meta-data', badge: 'ssrf_blocked', badgeClass: 'badge-rose', detail: 'Rejected link-local IPv4 before socket connect (0 network packets sent).' },
      { stage: '2. Parse http://[::ffff:127.0.0.1]/ & 2130706433', badge: 'ssrf_blocked', badgeClass: 'badge-rose', detail: 'IPv4-mapped IPv6 and integer IP literals normalized and blocked.' },
      { stage: '3. Public Host Check (DNS Pin + 302)', badge: 'fail / http_status', badgeClass: 'badge-amber', detail: 'DNS resolved once & pinned to SocketAddr; 302 → 169.254.169.254 never followed.' },
    ],
  },
};

export function ChaosPage({ client, baseUrl = 'http://localhost:8080' }: ChaosPageProps) {
  const [selectedMode, setSelectedMode] = useState<ChaosMode>('healthy');
  const [method, setMethod] = useState<'GET' | 'POST'>('POST');
  const [chaosKey, setChaosKey] = useState('demo-key-1');
  const [secret, setSecret] = useState('');
  const [payloadText, setPayloadText] = useState('{"event":"chaos.probe","source":"web"}');
  const [copiedMode, setCopiedMode] = useState<ChaosMode | null>(null);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [activeScenario, setActiveScenario] = useState<ScenarioId>('flaky_e2e');
  const [visibleSteps, setVisibleSteps] = useState<number>(SCENARIOS.flaky_e2e.steps.length);

  function runScenario(id: ScenarioId) {
    setActiveScenario(id);
    setVisibleSteps(1);
    const total = SCENARIOS[id].steps.length;
    for (let i = 2; i <= total; i++) {
      setTimeout(() => {
        setVisibleSteps((curr) => (curr < i ? i : curr));
      }, (i - 1) * 140);
    }
  }

  const normalizedBase = baseUrl.trim().replace(/\/+$/, '');

  const triggerMutation = useMutation({
    mutationFn: async () => {
      let parsedPayload: unknown = undefined;
      if (method === 'POST' && payloadText.trim()) {
        try {
          parsedPayload = JSON.parse(payloadText);
        } catch {
          parsedPayload = payloadText;
        }
      }

      const result = await client.triggerDemoReceiver(selectedMode, {
        method,
        chaosKey: selectedMode === 'flaky' && chaosKey.trim() ? chaosKey.trim() : undefined,
        secret: selectedMode === 'healthy' && secret.trim() ? secret.trim() : undefined,
        payload: parsedPayload,
      });

      return {
        result,
        mode: selectedMode,
        method,
        chaosKey: selectedMode === 'flaky' ? chaosKey.trim() || undefined : undefined,
      };
    },
    onSuccess: ({ result, mode, method: reqMethod, chaosKey: usedKey }) => {
      setErrorMessage(null);
      setHistory((prev) => [
        {
          id: Date.now(),
          mode,
          method: reqMethod,
          chaosKey: usedKey,
          timestamp: new Date().toLocaleTimeString(),
          ...result,
        },
        ...prev.slice(0, 9),
      ]);
    },
    onError: (err) => {
      setErrorMessage(formatError(err));
    },
  });

  function handleSubmit(e: FormEvent) {
    e.preventDefault();
    triggerMutation.mutate();
  }

  async function handleCopyUrl(mode: ChaosMode) {
    const url = `${normalizedBase}/api/demo/receiver/${mode}`;
    try {
      await navigator.clipboard?.writeText(url);
      setCopiedMode(mode);
      setTimeout(() => setCopiedMode((prev) => (prev === mode ? null : prev)), 1500);
    } catch {
      // Ignore clipboard errors
    }
  }

  const latest = history[0] ?? null;

  return (
    <section aria-label="Chaos Demo">
      <div className="page-header">
        <div>
          <h1 className="page-title">Chaos Demo</h1>
          <p className="page-subtitle">
            Test live webhook delivery behavior against healthy, flaky, slow, and down receivers.
          </p>
        </div>
      </div>

      <div style={{ display: 'flex', flexDirection: 'column', gap: 18 }}>
        {/* 4 Modes Overview + Quick Copyable URLs */}
        <div className="metric-grid">
          {CHAOS_MODES.map((item) => {
            const isActive = selectedMode === item.mode;
            const fullUrl = `${normalizedBase}/api/demo/receiver/${item.mode}`;
            return (
              <div
                key={item.mode}
                className="card"
                style={{
                  borderColor: isActive ? 'var(--border-focus)' : 'var(--border-subtle)',
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 10,
                }}
              >
                <div
                  style={{
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'center',
                    flexWrap: 'wrap',
                    gap: 8,
                  }}
                >
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => setSelectedMode(item.mode)}
                    aria-pressed={isActive}
                    style={{
                      borderColor: isActive ? 'var(--emerald-border)' : undefined,
                      background: isActive ? 'var(--emerald-bg)' : undefined,
                      color: isActive ? 'var(--emerald-text)' : undefined,
                    }}
                  >
                    <code className="mono">{item.title}</code>
                  </button>
                  <span className={`badge ${item.badgeClass}`}>{item.expectedStatus}</span>
                </div>

                <p style={{ margin: 0, fontSize: 12.5, color: 'var(--text-secondary)', flex: 1 }}>
                  {item.description}
                </p>

                <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                  <code
                    className="mono"
                    style={{
                      fontSize: 11,
                      color: 'var(--text-muted)',
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                      flex: 1,
                    }}
                    title={fullUrl}
                  >
                    /api/demo/receiver/{item.mode}
                  </code>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => handleCopyUrl(item.mode)}
                    aria-label={`Copy ${item.mode} URL`}
                  >
                    {copiedMode === item.mode ? <Check size={12} /> : <Copy size={12} />}
                    {copiedMode === item.mode ? 'Copied' : 'Copy'}
                  </button>
                </div>
              </div>
            );
          })}
        </div>

        {/* Interactive Sandbox */}
        <div className="split-layout">
          <form className="card" onSubmit={handleSubmit}>
            <p className="card-title">Interactive Chaos Receiver</p>

            <div className="form-grid">
              <div className="field">
                <label htmlFor="chaos-mode">Mode</label>
                <select
                  id="chaos-mode"
                  className="select"
                  value={selectedMode}
                  onChange={(e) => setSelectedMode(e.target.value as ChaosMode)}
                >
                  {CHAOS_MODES.map((m) => (
                    <option key={m.mode} value={m.mode}>
                      {m.mode} ({m.expectedStatus})
                    </option>
                  ))}
                </select>
              </div>

              <div className="field">
                <label htmlFor="chaos-method">HTTP Method</label>
                <select
                  id="chaos-method"
                  className="select"
                  value={method}
                  onChange={(e) => setMethod(e.target.value as 'GET' | 'POST')}
                >
                  <option value="POST">POST</option>
                  <option value="GET">GET</option>
                </select>
              </div>
            </div>

            {selectedMode === 'flaky' && (
              <div className="field" style={{ marginTop: 12 }}>
                <label htmlFor="chaos-key">X-Chaos-Key (for flaky attempt tracking)</label>
                <div style={{ display: 'flex', gap: 8 }}>
                  <input
                    id="chaos-key"
                    className="input"
                    value={chaosKey}
                    onChange={(e) => setChaosKey(e.target.value)}
                    placeholder="demo-key-1"
                  />
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => setChaosKey(`key-${Math.random().toString(36).slice(2, 8)}`)}
                    title="Generate a fresh key to reset flaky attempt count"
                  >
                    <RefreshCw size={13} />
                    New Key
                  </button>
                </div>
              </div>
            )}

            {selectedMode === 'healthy' && (
              <div className="field" style={{ marginTop: 12 }}>
                <label htmlFor="chaos-secret">Optional HMAC Secret (?secret=...)</label>
                <input
                  id="chaos-secret"
                  className="input"
                  value={secret}
                  onChange={(e) => setSecret(e.target.value)}
                  placeholder="Leave blank to skip HMAC check"
                />
              </div>
            )}

            {method === 'POST' && (
              <div className="field" style={{ marginTop: 12 }}>
                <label htmlFor="chaos-payload">JSON Body</label>
                <textarea
                  id="chaos-payload"
                  className="textarea"
                  rows={3}
                  value={payloadText}
                  onChange={(e) => setPayloadText(e.target.value)}
                />
              </div>
            )}

            <div style={{ marginTop: 14, display: 'flex', justifyContent: 'flex-end' }}>
              <button
                type="submit"
                className="btn btn-primary"
                disabled={triggerMutation.isPending}
              >
                <Play size={14} />
                {triggerMutation.isPending
                  ? 'Sending…'
                  : `Send ${method} /api/demo/receiver/${selectedMode}`}
              </button>
            </div>
          </form>

          {/* Response & History */}
          <div className="card">
            <p className="card-title">Live Response</p>

            {errorMessage && (
              <div className="alert-error" role="alert" style={{ marginBottom: 12 }}>
                {errorMessage}
              </div>
            )}

            {!latest && !errorMessage && (
              <div className="empty-state">
                Trigger a request to inspect HTTP status, round-trip latency, and JSON response
                body.
              </div>
            )}

            {latest && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                  <span className={`badge ${statusBadgeClass(latest.status)}`}>
                    HTTP {latest.status}
                  </span>
                  <span className="mono" style={{ fontSize: 13 }}>
                    {latest.latencyMs} ms
                  </span>
                  <code className="mono" style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                    {latest.method} /api/demo/receiver/{latest.mode}
                  </code>
                  {latest.chaosKey && (
                    <span className="badge badge-zinc">key: {latest.chaosKey}</span>
                  )}
                </div>

                <pre className="code-block" data-testid="chaos-response-body">
                  {typeof latest.body === 'string'
                    ? latest.body
                    : JSON.stringify(latest.body, null, 2)}
                </pre>
              </div>
            )}

            {history.length > 1 && (
              <div style={{ marginTop: 16 }}>
                <p className="card-title" style={{ marginBottom: 8 }}>
                  Recent Requests
                </p>
                <div className="timeline">
                  {history.slice(1).map((item) => (
                    <div
                      key={item.id}
                      className="timeline-item"
                      style={{
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                        gap: 8,
                        padding: '8px 10px',
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                        <span className={`badge ${statusBadgeClass(item.status)}`}>
                          {item.status}
                        </span>
                        <code className="mono" style={{ fontSize: 12 }}>
                          {item.mode}
                        </code>
                        {item.chaosKey && (
                          <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                            ({item.chaosKey})
                          </span>
                        )}
                      </div>
                      <div className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                        {item.latencyMs} ms · {item.timestamp}
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>
        </div>

        {/* End-to-End Architecture & Pipeline Showcase */}
        <div className="card">
          <div
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              flexWrap: 'wrap',
              gap: 10,
              marginBottom: 12,
            }}
          >
            <div>
              <p className="card-title" style={{ marginBottom: 4 }}>
                End-to-End Pipeline &amp; Security Showcase
              </p>
              <p style={{ margin: 0, fontSize: 12.5, color: 'var(--text-secondary)' }}>
                {SCENARIOS[activeScenario].summary}
              </p>
            </div>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
              {(Object.keys(SCENARIOS) as ScenarioId[]).map((id) => (
                <button
                  key={id}
                  type="button"
                  className={`btn btn-sm ${activeScenario === id ? 'btn-primary' : 'btn-secondary'}`}
                  onClick={() => runScenario(id)}
                >
                  <Play size={12} aria-hidden="true" />
                  {SCENARIOS[id].label}
                </button>
              ))}
            </div>
          </div>

          <div className="timeline">
            {SCENARIOS[activeScenario].steps.slice(0, visibleSteps).map((step) => (
              <div
                key={step.stage}
                className="timeline-item"
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'flex-start',
                  flexWrap: 'wrap',
                  gap: 8,
                }}
              >
                <div>
                  <div className="mono" style={{ fontSize: 12.5, fontWeight: 600 }}>
                    {step.stage}
                  </div>
                  <div style={{ fontSize: 12.5, color: 'var(--text-secondary)', marginTop: 3 }}>
                    {step.detail}
                  </div>
                </div>
                <span className={`badge ${step.badgeClass}`}>{step.badge}</span>
              </div>
            ))}
          </div>
        </div>
      </div>
    </section>
  );
}
