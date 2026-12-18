import { ApiRequestError } from './client';
import type {
  BulkReplayInput,
  BulkReplayResult,
  ChaosMode,
  CreateMonitorInput,
  CreateWebhookInput,
  DeliveryDetailView,
  DeliveryView,
  DemoReceiverResult,
  IncidentDetail,
  IncidentUpdateView,
  IncidentView,
  MetricsBucket,
  MetricsWindow,
  MonitorMetrics,
  MonitorView,
  PaginatedResponse,
  PatchMonitorInput,
  PatchWebhookInput,
  PublicStatusView,
  RotateSecretView,
  TestWebhookResult,
  WebhookCreatedView,
  WebhookEndpointView,
} from './types';

function daysAgoIso(days: number): string {
  return new Date(Date.now() - days * 86_400_000).toISOString();
}

function dayDate(daysAgo: number): string {
  return new Date(Date.now() - daysAgo * 86_400_000).toISOString().slice(0, 10);
}

function assertSafeTargetUrl(raw: string): void {
  let parsed: URL;
  try {
    parsed = new URL(raw);
  } catch {
    throw new ApiRequestError({
      type: 'about:blank',
      title: 'Bad Request',
      status: 400,
      detail: 'url: invalid URL',
    });
  }

  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new ApiRequestError({
      type: 'about:blank',
      title: 'Bad Request',
      status: 400,
      detail: 'url: unsupported URL scheme (only http/https allowed)',
    });
  }

  if (parsed.username || parsed.password) {
    throw new ApiRequestError({
      type: 'about:blank',
      title: 'Bad Request',
      status: 400,
      detail: 'url: URL userinfo is not allowed',
    });
  }

  const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, '');
  const isPrivateLiteral =
    host === 'localhost' ||
    host === '0.0.0.0' ||
    host === '::1' ||
    host === '::ffff:127.0.0.1' ||
    host === '2130706433' ||
    host.startsWith('127.') ||
    host.startsWith('10.') ||
    host.startsWith('192.168.') ||
    host.startsWith('169.254.') ||
    host.startsWith('0x7f') ||
    /^172\.(1[6-9]|2\d|3[01])\./.test(host) ||
    host.startsWith('fc') ||
    host.startsWith('fd') ||
    host.startsWith('fe80:');

  if (isPrivateLiteral) {
    throw new ApiRequestError({
      type: 'about:blank',
      title: 'Bad Request',
      status: 400,
      detail: 'url: target address is blocked by SSRF policy',
    });
  }
}

const DEMO_ORG_ID = '11111111-1111-4111-8111-111111111111';

export class DemoApiClient {
  private monitors: MonitorView[] = [
    {
      id: '22222222-2222-4222-8222-222222222201',
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      name: 'Checkout API',
      url: 'https://api.acme.dev/health',
      method: 'GET',
      header_names: ['X-Health-Token'],
      body: null,
      interval_sec: 60,
      timeout_ms: 10_000,
      expected_status_min: 200,
      expected_status_max: 299,
      expect_body_contains: 'ok',
      expect_json_pointer: '/status',
      expect_json_value: 'healthy',
      degraded_ms: 1500,
      degraded_threshold: 2,
      failure_threshold: 2,
      recovery_threshold: 2,
      status: 'up',
      consecutive_failures: 0,
      consecutive_successes: 48,
      consecutive_degraded: 0,
      next_check_at: new Date(Date.now() + 42_000).toISOString(),
      last_checked_at: new Date(Date.now() - 18_000).toISOString(),
      is_public: true,
      created_by: null,
      created_at: daysAgoIso(30),
      updated_at: new Date(Date.now() - 18_000).toISOString(),
    },
    {
      id: '22222222-2222-4222-8222-222222222202',
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      name: 'Search Edge Gateway',
      url: 'https://search.acme.dev/ready',
      method: 'GET',
      header_names: [],
      body: null,
      interval_sec: 60,
      timeout_ms: 10_000,
      expected_status_min: 200,
      expected_status_max: 299,
      expect_body_contains: null,
      expect_json_pointer: null,
      expect_json_value: null,
      degraded_ms: 1200,
      degraded_threshold: 2,
      failure_threshold: 2,
      recovery_threshold: 2,
      status: 'degraded',
      consecutive_failures: 0,
      consecutive_successes: 3,
      consecutive_degraded: 3,
      next_check_at: new Date(Date.now() + 31_000).toISOString(),
      last_checked_at: new Date(Date.now() - 29_000).toISOString(),
      is_public: true,
      created_by: null,
      created_at: daysAgoIso(25),
      updated_at: new Date(Date.now() - 29_000).toISOString(),
    },
    {
      id: '22222222-2222-4222-8222-222222222204',
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      name: 'Auth JWKS Endpoint',
      url: 'https://auth.acme.dev/.well-known/jwks.json',
      method: 'GET',
      header_names: [],
      body: null,
      interval_sec: 300,
      timeout_ms: 10_000,
      expected_status_min: 200,
      expected_status_max: 299,
      expect_body_contains: null,
      expect_json_pointer: '/keys/0/kty',
      expect_json_value: 'RSA',
      degraded_ms: 1500,
      degraded_threshold: 2,
      failure_threshold: 2,
      recovery_threshold: 2,
      status: 'up',
      consecutive_failures: 0,
      consecutive_successes: 120,
      consecutive_degraded: 0,
      next_check_at: new Date(Date.now() + 190_000).toISOString(),
      last_checked_at: new Date(Date.now() - 110_000).toISOString(),
      is_public: true,
      created_by: null,
      created_at: daysAgoIso(45),
      updated_at: new Date(Date.now() - 110_000).toISOString(),
    },
    {
      id: '22222222-2222-4222-8222-222222222203',
      organization_id: DEMO_ORG_ID,
      environment: 'staging',
      name: 'Billing Webhook Worker',
      url: 'https://staging-billing.acme.dev/healthz',
      method: 'HEAD',
      header_names: [],
      body: null,
      interval_sec: 300,
      timeout_ms: 10_000,
      expected_status_min: 200,
      expected_status_max: 299,
      expect_body_contains: null,
      expect_json_pointer: null,
      expect_json_value: null,
      degraded_ms: 1500,
      degraded_threshold: 2,
      failure_threshold: 2,
      recovery_threshold: 2,
      status: 'down',
      consecutive_failures: 4,
      consecutive_successes: 0,
      consecutive_degraded: 0,
      next_check_at: new Date(Date.now() + 120_000).toISOString(),
      last_checked_at: new Date(Date.now() - 180_000).toISOString(),
      is_public: false,
      created_by: null,
      created_at: daysAgoIso(14),
      updated_at: new Date(Date.now() - 180_000).toISOString(),
    },
  ];

  private incidents: IncidentDetail[] = [
    {
      id: '33333333-3333-4333-8333-333333333301',
      organization_id: DEMO_ORG_ID,
      monitor_id: '22222222-2222-4222-8222-222222222203',
      status: 'open',
      severity: 'major',
      opened_at: new Date(Date.now() - 18 * 60_000).toISOString(),
      acknowledged_at: null,
      acknowledged_by: null,
      resolved_at: null,
      mttr_seconds: null,
      root_cause: 'HTTP 503',
      updates: [
        {
          id: '44444444-4444-4444-8444-444444444401',
          incident_id: '33333333-3333-4333-8333-333333333301',
          organization_id: DEMO_ORG_ID,
          author_id: null,
          message: 'Investigating elevated 503 responses on staging billing worker.',
          is_public: true,
          created_at: new Date(Date.now() - 12 * 60_000).toISOString(),
        },
      ],
    },
    {
      id: '33333333-3333-4333-8333-333333333302',
      organization_id: DEMO_ORG_ID,
      monitor_id: '22222222-2222-4222-8222-222222222201',
      status: 'resolved',
      severity: 'major',
      opened_at: daysAgoIso(2),
      acknowledged_at: daysAgoIso(2),
      acknowledged_by: 'demo-sre',
      resolved_at: new Date(Date.now() - 2 * 86_400_000 + 420_000).toISOString(),
      mttr_seconds: 420,
      root_cause: 'timeout',
      updates: [
        {
          id: '44444444-4444-4444-8444-444444444402',
          incident_id: '33333333-3333-4333-8333-333333333302',
          organization_id: DEMO_ORG_ID,
          author_id: 'demo-sre',
          message: 'Upstream connection pool saturated; scaled replicas and confirmed recovery.',
          is_public: true,
          created_at: new Date(Date.now() - 2 * 86_400_000 + 300_000).toISOString(),
        },
      ],
    },
  ];

  private webhooks: WebhookEndpointView[] = [
    {
      id: '55555555-5555-4555-8555-555555555501',
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      url: 'https://hooks.slack.example/services/demo',
      subscribed_events: ['incident.opened', 'incident.resolved', 'cert.expiring'],
      status: 'active',
      consecutive_dlq_count: 0,
      last_dlq_at: null,
      secret_grace_until: new Date(Date.now() + 18 * 3_600_000).toISOString(),
      created_at: daysAgoIso(20),
      updated_at: daysAgoIso(1),
    },
    {
      id: '55555555-5555-4555-8555-555555555502',
      organization_id: DEMO_ORG_ID,
      environment: 'staging',
      url: 'https://pagerduty.example/relaypulse/events',
      subscribed_events: ['incident.opened', 'incident.acknowledged', 'monitor.degraded'],
      status: 'auto_disabled',
      consecutive_dlq_count: 25,
      last_dlq_at: new Date(Date.now() - 45 * 60_000).toISOString(),
      secret_grace_until: null,
      created_at: daysAgoIso(12),
      updated_at: new Date(Date.now() - 45 * 60_000).toISOString(),
    },
  ];

  private deliveries: DeliveryDetailView[] = [
    {
      id: '66666666-6666-4666-8666-666666666601',
      organization_id: DEMO_ORG_ID,
      event_id: '77777777-7777-4777-8777-777777777701',
      event_type: 'incident.opened',
      endpoint_id: '55555555-5555-4555-8555-555555555501',
      endpoint_url: 'https://hooks.slack.example/services/demo',
      status: 'dead_letter',
      attempt_count: 7,
      next_attempt_at: new Date(Date.now() - 60_000).toISOString(),
      last_http_status: 503,
      last_latency_ms: 412,
      is_replay: false,
      replayed_from_id: null,
      created_at: new Date(Date.now() - 8 * 3_600_000).toISOString(),
      updated_at: new Date(Date.now() - 60_000).toISOString(),
      event: {
        id: '77777777-7777-4777-8777-777777777701',
        type: 'incident.opened',
        payload: {
          event_id: '77777777-7777-4777-8777-777777777701',
          type: 'incident.opened',
          api_version: '2026-01-01',
          occurred_at: new Date(Date.now() - 8 * 3_600_000).toISOString(),
          organization_id: DEMO_ORG_ID,
          environment: 'production',
          data: {
            incident_id: '33333333-3333-4333-8333-333333333301',
            monitor_name: 'Billing Webhook Worker',
            reason: 'HTTP 503',
          },
        },
        created_at: new Date(Date.now() - 8 * 3_600_000).toISOString(),
      },
      attempts: [
        {
          id: 1,
          attempt_number: 1,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666601',
            'x-relaypulse-event': 'incident.opened',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 503,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"error":"upstream temporarily unavailable (attempt 1, next retry ~10s)"}',
          latency_ms: 198,
          error_reason: 'http 503',
          attempted_at: new Date(Date.now() - 8 * 3_600_000).toISOString(),
        },
        {
          id: 2,
          attempt_number: 2,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666601',
            'x-relaypulse-event': 'incident.opened',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 503,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"error":"upstream temporarily unavailable (attempt 2, next retry ~30s)"}',
          latency_ms: 215,
          error_reason: 'http 503',
          attempted_at: new Date(Date.now() - 8 * 3_600_000 + 11_000).toISOString(),
        },
        {
          id: 3,
          attempt_number: 3,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666601',
            'x-relaypulse-event': 'incident.opened',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 503,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"error":"upstream temporarily unavailable (attempt 3, next retry ~2m)"}',
          latency_ms: 244,
          error_reason: 'http 503',
          attempted_at: new Date(Date.now() - 8 * 3_600_000 + 42_000).toISOString(),
        },
        {
          id: 4,
          attempt_number: 4,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666601',
            'x-relaypulse-event': 'incident.opened',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 503,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"error":"upstream temporarily unavailable (attempt 4, next retry ~10m)"}',
          latency_ms: 301,
          error_reason: 'http 503',
          attempted_at: new Date(Date.now() - 8 * 3_600_000 + 165_000).toISOString(),
        },
        {
          id: 5,
          attempt_number: 5,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666601',
            'x-relaypulse-event': 'incident.opened',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 503,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"error":"upstream temporarily unavailable (attempt 5, next retry ~1h)"}',
          latency_ms: 350,
          error_reason: 'http 503',
          attempted_at: new Date(Date.now() - 7 * 3_600_000).toISOString(),
        },
        {
          id: 6,
          attempt_number: 6,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666601',
            'x-relaypulse-event': 'incident.opened',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 503,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"error":"upstream temporarily unavailable (attempt 6, next retry ~6h)"}',
          latency_ms: 389,
          error_reason: 'http 503',
          attempted_at: new Date(Date.now() - 6 * 3_600_000).toISOString(),
        },
        {
          id: 7,
          attempt_number: 7,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666601',
            'x-relaypulse-event': 'incident.opened',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 503,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"error":"max attempts (7) exhausted -> moved to dead_letter"}',
          latency_ms: 412,
          error_reason: 'http 503',
          attempted_at: new Date(Date.now() - 60_000).toISOString(),
        },
      ],
    },
    {
      id: '66666666-6666-4666-8666-666666666602',
      organization_id: DEMO_ORG_ID,
      event_id: '77777777-7777-4777-8777-777777777702',
      event_type: 'cert.expiring',
      endpoint_id: '55555555-5555-4555-8555-555555555501',
      endpoint_url: 'https://hooks.slack.example/services/demo',
      status: 'delivered',
      attempt_count: 1,
      next_attempt_at: daysAgoIso(1),
      last_http_status: 200,
      last_latency_ms: 64,
      is_replay: false,
      replayed_from_id: null,
      created_at: daysAgoIso(1),
      updated_at: daysAgoIso(1),
      event: {
        id: '77777777-7777-4777-8777-777777777702',
        type: 'cert.expiring',
        payload: {
          event_id: '77777777-7777-4777-8777-777777777702',
          type: 'cert.expiring',
          api_version: '2026-01-01',
          occurred_at: daysAgoIso(1),
          organization_id: DEMO_ORG_ID,
          environment: 'production',
          data: {
            monitor_id: '22222222-2222-4222-8222-222222222204',
            monitor_name: 'Auth JWKS Endpoint',
            target_url: 'https://auth.acme.dev/.well-known/jwks.json',
            days_remaining: 7,
            threshold_days: 7,
          },
        },
        created_at: daysAgoIso(1),
      },
      attempts: [
        {
          id: 8,
          attempt_number: 1,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666602',
            'x-relaypulse-event': 'cert.expiring',
            'x-relaypulse-signature': '[redacted dual-secret t=...,v1=...,v1=...]',
          },
          response_status: 200,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"ok":true,"dual_secret_verified":true}',
          latency_ms: 64,
          error_reason: null,
          attempted_at: daysAgoIso(1),
        },
      ],
    },
  ];

  private flakyCounts = new Map<string, number>();

  async getMonitors(params?: {
    environment?: string;
    status?: string;
  }): Promise<PaginatedResponse<MonitorView>> {
    const items = this.monitors.filter((m) => {
      if (params?.environment && m.environment !== params.environment) return false;
      if (params?.status && m.status !== params.status) return false;
      return true;
    });
    return { items, next_cursor: null };
  }

  async createMonitor(input: CreateMonitorInput): Promise<MonitorView> {
    assertSafeTargetUrl(input.url);
    const now = new Date().toISOString();
    const created: MonitorView = {
      id: crypto.randomUUID(),
      organization_id: DEMO_ORG_ID,
      environment: input.environment,
      name: input.name,
      url: input.url,
      method: input.method ?? 'GET',
      header_names: Object.keys(input.headers ?? {}),
      body: input.body ?? null,
      interval_sec: input.interval_sec,
      timeout_ms: input.timeout_ms ?? 10_000,
      expected_status_min: input.expected_status_min ?? 200,
      expected_status_max: input.expected_status_max ?? 299,
      expect_body_contains: input.expect_body_contains ?? null,
      expect_json_pointer: input.expect_json_pointer ?? null,
      expect_json_value: input.expect_json_value ?? null,
      degraded_ms: input.degraded_ms ?? 1500,
      degraded_threshold: input.degraded_threshold ?? 2,
      failure_threshold: input.failure_threshold ?? 2,
      recovery_threshold: input.recovery_threshold ?? 2,
      status: 'up',
      consecutive_failures: 0,
      consecutive_successes: 1,
      consecutive_degraded: 0,
      next_check_at: now,
      last_checked_at: now,
      is_public: input.is_public ?? false,
      created_by: 'demo-user',
      created_at: now,
      updated_at: now,
    };
    this.monitors = [created, ...this.monitors];
    return created;
  }

  async patchMonitor(id: string, input: PatchMonitorInput): Promise<MonitorView> {
    if (input.url) assertSafeTargetUrl(input.url);
    const idx = this.monitors.findIndex((m) => m.id === id);
    if (idx < 0) throw new Error('Monitor not found');
    const prev = this.monitors[idx];
    const next: MonitorView = {
      ...prev,
      ...input,
      status:
        input.status === 'paused'
          ? 'paused'
          : input.status === 'active'
            ? 'pending'
            : prev.status,
      updated_at: new Date().toISOString(),
    };
    this.monitors[idx] = next;
    return next;
  }

  async deleteMonitor(id: string): Promise<void> {
    this.monitors = this.monitors.filter((m) => m.id !== id);
  }

  async getMonitorMetrics(id: string, window: MetricsWindow = '24h'): Promise<MonitorMetrics> {
    const monitor = this.monitors.find((m) => m.id === id);
    const isDeg = monitor?.status === 'degraded';
    const base = isDeg ? 1650 : 145;
    const count = window === '24h' ? 12 : 14;
    const series: MetricsBucket[] = Array.from({ length: count }, (_, idx) => ({
      bucket: new Date(Date.now() - (count - idx) * 3_600_000).toISOString(),
      total_checks: 20,
      successful_checks: idx === 5 ? 19 : 20,
      uptime_pct: idx === 5 ? 95.0 : 100.0,
      avg_latency_ms: Math.round(base + Math.sin(idx) * 35),
      p95_latency_ms: Math.round(base * 1.45 + idx * 4),
    }));
    return {
      monitor_id: id,
      window,
      total_checks: count * 20,
      successful_checks: count * 20 - 1,
      uptime_pct: 99.58,
      avg_latency_ms: base,
      p50_latency_ms: base - 12,
      p95_latency_ms: Math.round(base * 1.45),
      p99_latency_ms: Math.round(base * 1.75),
      series,
    };
  }

  async getIncidents(params?: { status?: string }): Promise<PaginatedResponse<IncidentView>> {
    const items = this.incidents.filter((i) => !params?.status || i.status === params.status);
    return { items, next_cursor: null };
  }

  async getIncident(id: string): Promise<IncidentDetail> {
    const found = this.incidents.find((i) => i.id === id);
    if (!found) throw new Error('Incident not found');
    return found;
  }

  async ackIncident(id: string): Promise<IncidentView> {
    const idx = this.incidents.findIndex((i) => i.id === id);
    if (idx < 0) throw new Error('Incident not found');
    const updated: IncidentDetail = {
      ...this.incidents[idx],
      status: 'acknowledged',
      acknowledged_at: new Date().toISOString(),
      acknowledged_by: 'demo-user',
    };
    this.incidents[idx] = updated;
    return updated;
  }

  async postIncidentUpdate(
    id: string,
    input: { message: string; is_public?: boolean },
  ): Promise<IncidentUpdateView> {
    const idx = this.incidents.findIndex((i) => i.id === id);
    if (idx < 0) throw new Error('Incident not found');
    const update: IncidentUpdateView = {
      id: crypto.randomUUID(),
      incident_id: id,
      organization_id: DEMO_ORG_ID,
      author_id: 'demo-user',
      message: input.message,
      is_public: input.is_public ?? true,
      created_at: new Date().toISOString(),
    };
    this.incidents[idx] = {
      ...this.incidents[idx],
      updates: [...this.incidents[idx].updates, update],
    };
    return update;
  }

  async getWebhooks(): Promise<PaginatedResponse<WebhookEndpointView>> {
    return { items: this.webhooks, next_cursor: null };
  }

  async createWebhook(input: CreateWebhookInput): Promise<WebhookCreatedView> {
    assertSafeTargetUrl(input.url);
    const now = new Date().toISOString();
    const ep: WebhookEndpointView = {
      id: crypto.randomUUID(),
      organization_id: DEMO_ORG_ID,
      environment: input.environment,
      url: input.url,
      subscribed_events: input.subscribed_events,
      status: 'active',
      consecutive_dlq_count: 0,
      last_dlq_at: null,
      secret_grace_until: null,
      created_at: now,
      updated_at: now,
    };
    this.webhooks = [ep, ...this.webhooks];
    return { ...ep, secret: `whsec_demo_${crypto.randomUUID().replace(/-/g, '')}` };
  }

  async patchWebhook(id: string, input: PatchWebhookInput): Promise<WebhookEndpointView> {
    if (input.url) assertSafeTargetUrl(input.url);
    const idx = this.webhooks.findIndex((w) => w.id === id);
    if (idx < 0) throw new Error('Webhook not found');
    const prev = this.webhooks[idx];
    const updated: WebhookEndpointView = {
      ...prev,
      ...input,
      consecutive_dlq_count:
        input.status === 'active' && prev.status === 'auto_disabled'
          ? 0
          : prev.consecutive_dlq_count,
      updated_at: new Date().toISOString(),
    };
    this.webhooks[idx] = updated;
    return updated;
  }

  async deleteWebhook(id: string): Promise<void> {
    this.webhooks = this.webhooks.filter((w) => w.id !== id);
  }

  async rotateWebhookSecret(id: string): Promise<RotateSecretView> {
    const graceUntil = new Date(Date.now() + 86_400_000).toISOString();
    this.webhooks = this.webhooks.map((w) =>
      w.id === id ? { ...w, secret_grace_until: graceUntil, updated_at: new Date().toISOString() } : w,
    );
    return {
      secret: `whsec_demo_${crypto.randomUUID().replace(/-/g, '')}`,
      secret_grace_until: graceUntil,
    };
  }

  async testWebhook(id: string): Promise<TestWebhookResult> {
    const ep = this.webhooks.find((w) => w.id === id);
    const eventId = crypto.randomUUID();
    const deliveryId = crypto.randomUUID();
    const now = new Date().toISOString();
    this.deliveries = [
      {
        id: deliveryId,
        organization_id: DEMO_ORG_ID,
        event_id: eventId,
        event_type: 'webhook.test',
        endpoint_id: id,
        endpoint_url: ep?.url ?? 'https://example.com/webhook',
        status: 'delivered',
        attempt_count: 1,
        next_attempt_at: now,
        last_http_status: 200,
        last_latency_ms: 84,
        is_replay: false,
        replayed_from_id: null,
        created_at: now,
        updated_at: now,
        event: {
          id: eventId,
          type: 'webhook.test',
          payload: { event_id: eventId, type: 'webhook.test', data: { demo: true } },
          created_at: now,
        },
        attempts: [
          {
            id: this.deliveries.length + 20,
            attempt_number: 1,
            request_headers: {
              'content-type': 'application/json',
              'x-relaypulse-event': 'webhook.test',
              'x-relaypulse-signature': '[redacted]',
            },
            response_status: 200,
            response_headers: { 'content-type': 'application/json' },
            response_body_preview: '{"ok":true}',
            latency_ms: 84,
            error_reason: null,
            attempted_at: now,
          },
        ],
      },
      ...this.deliveries,
    ];
    return { event_id: eventId, delivery_id: deliveryId };
  }

  async getDeliveries(params?: {
    status?: string;
    event_type?: string;
  }): Promise<PaginatedResponse<DeliveryView>> {
    const items = this.deliveries.filter((d) => {
      if (params?.status && d.status !== params.status) return false;
      if (params?.event_type && d.event_type !== params.event_type) return false;
      return true;
    });
    return { items, next_cursor: null };
  }

  async getDelivery(id: string): Promise<DeliveryDetailView> {
    const found = this.deliveries.find((d) => d.id === id);
    if (!found) throw new Error('Delivery not found');
    return found;
  }

  async replayDelivery(id: string): Promise<DeliveryView> {
    const orig = this.deliveries.find((d) => d.id === id);
    if (!orig) throw new Error('Delivery not found');
    const now = new Date().toISOString();
    const replayId = crypto.randomUUID();
    const replay: DeliveryDetailView = {
      ...orig,
      id: replayId,
      status: 'delivered',
      attempt_count: 1,
      last_http_status: 200,
      last_latency_ms: 68,
      is_replay: true,
      replayed_from_id: id,
      created_at: now,
      updated_at: now,
      attempts: [
        {
          id: this.deliveries.length + 30,
          attempt_number: 1,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': replayId,
            'x-relaypulse-event': orig.event_type,
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 200,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"ok":true,"replayed":true}',
          latency_ms: 68,
          error_reason: null,
          attempted_at: now,
        },
      ],
    };
    this.deliveries = [replay, ...this.deliveries];
    return replay;
  }

  async bulkReplayDeliveries(input: BulkReplayInput): Promise<BulkReplayResult> {
    const matches = this.deliveries.filter((d) => {
      if (d.status !== 'dead_letter') return false;
      if (input.event_type && d.event_type !== input.event_type) return false;
      if (input.endpoint_id && d.endpoint_id !== input.endpoint_id) return false;
      return true;
    });
    const ids: string[] = [];
    for (const m of matches) {
      const r = await this.replayDelivery(m.id);
      ids.push(r.id);
    }
    return { enqueued_count: ids.length, delivery_ids: ids };
  }

  async getPublicStatus(slug: string): Promise<PublicStatusView> {
    const publicMonitors = this.monitors.filter((m) => m.is_public);
    const hasDown = publicMonitors.some((m) => m.status === 'down');
    const hasDeg = publicMonitors.some((m) => m.status === 'degraded');
    const overall_status = hasDown
      ? 'major_outage'
      : hasDeg
        ? 'degraded'
        : 'operational';

    return {
      organization: { name: slug === 'acme' ? 'Acme Corp (Demo)' : slug, slug },
      overall_status,
      monitors: publicMonitors.map((m) => ({
        id: m.id,
        name: m.name,
        environment: m.environment,
        status: m.status,
        last_checked_at: m.last_checked_at,
        days: Array.from({ length: 90 }, (_, i) => {
          const daysAgo = 89 - i;
          const avg = m.status === 'degraded' ? 1620 : 140;
          const hadDip = daysAgo === 2 || daysAgo === 19;
          return {
            day: dayDate(daysAgo),
            total_checks: 1440,
            successful_checks: hadDip ? 1433 : 1440,
            uptime_pct: hadDip ? 99.51 : 100,
            avg_latency_ms: avg,
            p95_latency_ms: Math.round(avg * 1.45),
            downtime_seconds: hadDip ? 420 : 0,
          };
        }),
      })),
      incidents: this.incidents
        .filter((i) => i.updates.some((u) => u.is_public))
        .map((i) => ({
          id: i.id,
          monitor_id: i.monitor_id,
          status: i.status,
          severity: i.severity,
          opened_at: i.opened_at,
          acknowledged_at: i.acknowledged_at,
          resolved_at: i.resolved_at,
          mttr_seconds: i.mttr_seconds,
          root_cause: i.root_cause,
          updates: i.updates
            .filter((u) => u.is_public)
            .map((u) => ({ id: u.id, message: u.message, created_at: u.created_at })),
        })),
    };
  }

  async triggerDemoReceiver(
    mode: ChaosMode,
    options?: {
      method?: 'GET' | 'POST';
      secret?: string;
      chaosKey?: string;
      payload?: unknown;
      headers?: Record<string, string>;
    },
  ): Promise<DemoReceiverResult> {
    if (mode === 'healthy') {
      await new Promise((r) => setTimeout(r, 80));
      return {
        status: 200,
        latencyMs: 82,
        body: { mode: 'healthy', signature_valid: options?.secret ? true : null, demo: true },
      };
    }
    if (mode === 'flaky') {
      const key = options?.chaosKey || 'default';
      const n = (this.flakyCounts.get(key) ?? 0) + 1;
      this.flakyCounts.set(key, n);
      if (n <= 2) {
        return {
          status: 503,
          latencyMs: 14,
          body: { mode: 'flaky', attempt: n, error: 'simulated transient 503' },
        };
      }
      return { status: 200, latencyMs: 18, body: { mode: 'flaky', attempt: n } };
    }
    if (mode === 'slow') {
      await new Promise((r) => setTimeout(r, 600));
      return { status: 200, latencyMs: 2510, body: { mode: 'slow', simulated: true } };
    }
    return { status: 500, latencyMs: 9, body: { mode: 'down' } };
  }
}
