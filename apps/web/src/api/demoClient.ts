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

function minsAgoIso(mins: number): string {
  return new Date(Date.now() - mins * 60_000).toISOString();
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

const MON_CHECKOUT = '22222222-2222-4222-8222-222222222201';
const MON_SEARCH = '22222222-2222-4222-8222-222222222202';
const MON_BILLING = '22222222-2222-4222-8222-222222222203';
const MON_AUTH = '22222222-2222-4222-8222-222222222204';
const MON_ORDERS = '22222222-2222-4222-8222-222222222205';
const MON_INVOICES = '22222222-2222-4222-8222-222222222206';

const EP_SLACK = '55555555-5555-4555-8555-555555555501';
const EP_PAGERDUTY = '55555555-5555-4555-8555-555555555502';
const EP_STAGING = '55555555-5555-4555-8555-555555555503';
const EP_DEV = '55555555-5555-4555-8555-555555555504';

export class DemoApiClient {
  private monitors: MonitorView[] = [
    {
      id: MON_CHECKOUT,
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      name: 'Checkout Payment API',
      url: 'https://checkout.acme.dev/v2/health',
      method: 'POST',
      header_names: ['X-Health-Token', 'X-Region'],
      body: '{"probe":"synthetic"}',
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
      consecutive_successes: 142,
      consecutive_degraded: 0,
      next_check_at: new Date(Date.now() + 42_000).toISOString(),
      last_checked_at: new Date(Date.now() - 18_000).toISOString(),
      is_public: true,
      created_by: 'alice@acme.dev',
      created_at: daysAgoIso(60),
      updated_at: new Date(Date.now() - 18_000).toISOString(),
    },
    {
      id: MON_SEARCH,
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      name: 'Search & Catalog Edge',
      url: 'https://search.acme.dev/ready',
      method: 'GET',
      header_names: ['X-Edge-Pop'],
      body: null,
      interval_sec: 60,
      timeout_ms: 10_000,
      expected_status_min: 200,
      expected_status_max: 299,
      expect_body_contains: null,
      expect_json_pointer: '/index_ready',
      expect_json_value: 'true',
      degraded_ms: 1200,
      degraded_threshold: 2,
      failure_threshold: 2,
      recovery_threshold: 2,
      status: 'degraded',
      consecutive_failures: 0,
      consecutive_successes: 14,
      consecutive_degraded: 4,
      next_check_at: new Date(Date.now() + 31_000).toISOString(),
      last_checked_at: new Date(Date.now() - 29_000).toISOString(),
      is_public: true,
      created_by: 'oncall-sre@acme.dev',
      created_at: daysAgoIso(45),
      updated_at: new Date(Date.now() - 29_000).toISOString(),
    },
    {
      id: MON_AUTH,
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      name: 'Auth JWKS & OAuth2',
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
      consecutive_successes: 310,
      consecutive_degraded: 0,
      next_check_at: new Date(Date.now() + 190_000).toISOString(),
      last_checked_at: new Date(Date.now() - 110_000).toISOString(),
      is_public: true,
      created_by: 'secops@acme.dev',
      created_at: daysAgoIso(90),
      updated_at: new Date(Date.now() - 110_000).toISOString(),
    },
    {
      id: MON_ORDERS,
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      name: 'Order Fulfillment Queue',
      url: 'https://orders.acme.dev/healthz',
      method: 'GET',
      header_names: ['Authorization'],
      body: null,
      interval_sec: 30,
      timeout_ms: 8_000,
      expected_status_min: 200,
      expected_status_max: 204,
      expect_body_contains: null,
      expect_json_pointer: '/queue_healthy',
      expect_json_value: 'true',
      degraded_ms: 900,
      degraded_threshold: 2,
      failure_threshold: 3,
      recovery_threshold: 2,
      status: 'up',
      consecutive_failures: 0,
      consecutive_successes: 89,
      consecutive_degraded: 0,
      next_check_at: new Date(Date.now() + 12_000).toISOString(),
      last_checked_at: new Date(Date.now() - 18_000).toISOString(),
      is_public: true,
      created_by: 'alice@acme.dev',
      created_at: daysAgoIso(35),
      updated_at: new Date(Date.now() - 18_000).toISOString(),
    },
    {
      id: MON_BILLING,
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
      created_by: 'bruno@acme.dev',
      created_at: daysAgoIso(14),
      updated_at: new Date(Date.now() - 180_000).toISOString(),
    },
    {
      id: MON_INVOICES,
      organization_id: DEMO_ORG_ID,
      environment: 'development',
      name: 'Legacy Invoice Importer',
      url: 'https://dev-invoices.acme.dev/ping',
      method: 'GET',
      header_names: ['X-Dev-Bypass'],
      body: null,
      interval_sec: 900,
      timeout_ms: 15_000,
      expected_status_min: 200,
      expected_status_max: 299,
      expect_body_contains: 'pong',
      expect_json_pointer: null,
      expect_json_value: null,
      degraded_ms: 2500,
      degraded_threshold: 3,
      failure_threshold: 3,
      recovery_threshold: 2,
      status: 'paused',
      consecutive_failures: 0,
      consecutive_successes: 0,
      consecutive_degraded: 0,
      next_check_at: new Date(Date.now() + 600_000).toISOString(),
      last_checked_at: daysAgoIso(3),
      is_public: false,
      created_by: 'bruno@acme.dev',
      created_at: daysAgoIso(20),
      updated_at: daysAgoIso(3),
    },
  ];

  private incidents: IncidentDetail[] = [
    {
      id: '33333333-3333-4333-8333-333333333301',
      organization_id: DEMO_ORG_ID,
      monitor_id: MON_BILLING,
      status: 'open',
      severity: 'critical',
      opened_at: minsAgoIso(18),
      acknowledged_at: null,
      acknowledged_by: null,
      resolved_at: null,
      mttr_seconds: null,
      root_cause: 'HTTP 503 Service Unavailable',
      updates: [
        {
          id: '44444444-4444-4444-8444-444444444401',
          incident_id: '33333333-3333-4333-8333-333333333301',
          organization_id: DEMO_ORG_ID,
          author_id: null,
          message: 'Investigating elevated 503 responses on staging billing worker.',
          is_public: true,
          created_at: minsAgoIso(15),
        },
        {
          id: '44444444-4444-4444-8444-444444444402',
          incident_id: '33333333-3333-4333-8333-333333333301',
          organization_id: DEMO_ORG_ID,
          author_id: 'bruno@acme.dev',
          message: 'Internal note: Stripe sandbox webhook secret rotation triggered pod crashloop.',
          is_public: false,
          created_at: minsAgoIso(9),
        },
      ],
    },
    {
      id: '33333333-3333-4333-8333-333333333302',
      organization_id: DEMO_ORG_ID,
      monitor_id: MON_SEARCH,
      status: 'acknowledged',
      severity: 'major',
      opened_at: minsAgoIso(42),
      acknowledged_at: minsAgoIso(25),
      acknowledged_by: 'oncall-sre@acme.dev',
      resolved_at: null,
      mttr_seconds: null,
      root_cause: 'latency > 1200ms (p95: 1840ms)',
      updates: [
        {
          id: '44444444-4444-4444-8444-444444444403',
          incident_id: '33333333-3333-4333-8333-333333333302',
          organization_id: DEMO_ORG_ID,
          author_id: 'oncall-sre@acme.dev',
          message: 'Search & Catalog Edge experiencing elevated read latency in sa-east-1.',
          is_public: true,
          created_at: minsAgoIso(24),
        },
        {
          id: '44444444-4444-4444-8444-444444444404',
          incident_id: '33333333-3333-4333-8333-333333333302',
          organization_id: DEMO_ORG_ID,
          author_id: 'oncall-sre@acme.dev',
          message: 'Internal note: Rebalancing read-replica connections; monitoring p95.',
          is_public: false,
          created_at: minsAgoIso(12),
        },
      ],
    },
    {
      id: '33333333-3333-4333-8333-333333333303',
      organization_id: DEMO_ORG_ID,
      monitor_id: MON_CHECKOUT,
      status: 'resolved',
      severity: 'major',
      opened_at: daysAgoIso(2),
      acknowledged_at: daysAgoIso(2),
      acknowledged_by: 'alice@acme.dev',
      resolved_at: new Date(Date.now() - 2 * 86_400_000 + 420_000).toISOString(),
      mttr_seconds: 420,
      root_cause: 'timeout (10000ms)',
      updates: [
        {
          id: '44444444-4444-4444-8444-444444444405',
          incident_id: '33333333-3333-4333-8333-333333333303',
          organization_id: DEMO_ORG_ID,
          author_id: 'alice@acme.dev',
          message: 'Upstream connection pool saturated; scaled replicas from 4 to 8.',
          is_public: true,
          created_at: new Date(Date.now() - 2 * 86_400_000 + 210_000).toISOString(),
        },
        {
          id: '44444444-4444-4444-8444-444444444406',
          incident_id: '33333333-3333-4333-8333-333333333303',
          organization_id: DEMO_ORG_ID,
          author_id: 'alice@acme.dev',
          message: 'Checkout Payment API recovered after 2 consecutive healthy checks (MTTR 7m 0s).',
          is_public: true,
          created_at: new Date(Date.now() - 2 * 86_400_000 + 420_000).toISOString(),
        },
      ],
    },
    {
      id: '33333333-3333-4333-8333-333333333304',
      organization_id: DEMO_ORG_ID,
      monitor_id: MON_ORDERS,
      status: 'resolved',
      severity: 'minor',
      opened_at: daysAgoIso(6),
      acknowledged_at: daysAgoIso(6),
      acknowledged_by: 'oncall-sre@acme.dev',
      resolved_at: new Date(Date.now() - 6 * 86_400_000 + 195_000).toISOString(),
      mttr_seconds: 195,
      root_cause: 'assertion_failed (/queue_healthy)',
      updates: [
        {
          id: '44444444-4444-4444-8444-444444444407',
          incident_id: '33333333-3333-4333-8333-333333333304',
          organization_id: DEMO_ORG_ID,
          author_id: 'oncall-sre@acme.dev',
          message: 'Worker consumers drained backlog; /queue_healthy returned true.',
          is_public: true,
          created_at: new Date(Date.now() - 6 * 86_400_000 + 195_000).toISOString(),
        },
      ],
    },
  ];

  private webhooks: WebhookEndpointView[] = [
    {
      id: EP_SLACK,
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      url: 'https://hooks.slack.com/services/T04ACME/B09OPS/demo',
      subscribed_events: ['incident.opened', 'incident.resolved', 'cert.expiring'],
      status: 'active',
      consecutive_dlq_count: 0,
      last_dlq_at: null,
      secret_grace_until: new Date(Date.now() + 18 * 3_600_000).toISOString(),
      created_at: daysAgoIso(20),
      updated_at: daysAgoIso(1),
    },
    {
      id: EP_PAGERDUTY,
      organization_id: DEMO_ORG_ID,
      environment: 'production',
      url: 'https://events.pagerduty.com/v2/enqueue',
      subscribed_events: [
        'incident.opened',
        'incident.acknowledged',
        'incident.resolved',
        'monitor.degraded',
      ],
      status: 'active',
      consecutive_dlq_count: 1,
      last_dlq_at: daysAgoIso(4),
      secret_grace_until: null,
      created_at: daysAgoIso(35),
      updated_at: daysAgoIso(2),
    },
    {
      id: EP_STAGING,
      organization_id: DEMO_ORG_ID,
      environment: 'staging',
      url: 'https://ops-mirror.staging.acme.dev/webhooks/relaypulse',
      subscribed_events: ['incident.opened', 'incident.updated', 'monitor.degraded'],
      status: 'auto_disabled',
      consecutive_dlq_count: 25,
      last_dlq_at: minsAgoIso(45),
      secret_grace_until: null,
      created_at: daysAgoIso(12),
      updated_at: minsAgoIso(45),
    },
    {
      id: EP_DEV,
      organization_id: DEMO_ORG_ID,
      environment: 'development',
      url: 'https://dev-tunnel.acme.dev/hooks/relaypulse',
      subscribed_events: ['webhook.test', 'incident.opened'],
      status: 'paused',
      consecutive_dlq_count: 0,
      last_dlq_at: null,
      secret_grace_until: null,
      created_at: daysAgoIso(8),
      updated_at: daysAgoIso(2),
    },
  ];

  private deliveries: DeliveryDetailView[] = [
    {
      id: '66666666-6666-4666-8666-666666666601',
      organization_id: DEMO_ORG_ID,
      event_id: '77777777-7777-4777-8777-777777777701',
      event_type: 'incident.opened',
      endpoint_id: EP_STAGING,
      endpoint_url: 'https://ops-mirror.staging.acme.dev/webhooks/relaypulse',
      status: 'dead_letter',
      attempt_count: 7,
      next_attempt_at: minsAgoIso(1),
      last_http_status: 503,
      last_latency_ms: 412,
      is_replay: false,
      replayed_from_id: null,
      created_at: new Date(Date.now() - 8 * 3_600_000).toISOString(),
      updated_at: minsAgoIso(1),
      event: {
        id: '77777777-7777-4777-8777-777777777701',
        type: 'incident.opened',
        payload: {
          event_id: '77777777-7777-4777-8777-777777777701',
          type: 'incident.opened',
          api_version: '2026-01-01',
          occurred_at: new Date(Date.now() - 8 * 3_600_000).toISOString(),
          organization_id: DEMO_ORG_ID,
          environment: 'staging',
          data: {
            incident_id: '33333333-3333-4333-8333-333333333301',
            monitor_id: MON_BILLING,
            monitor_name: 'Billing Webhook Worker',
            reason: 'HTTP 503 Service Unavailable',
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
          response_body_preview: '{"error":"upstream unavailable (attempt 1 -> retry ~10s)"}',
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
          response_body_preview: '{"error":"upstream unavailable (attempt 2 -> retry ~30s)"}',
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
          response_body_preview: '{"error":"upstream unavailable (attempt 3 -> retry ~2m)"}',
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
          response_body_preview: '{"error":"upstream unavailable (attempt 4 -> retry ~10m)"}',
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
          response_body_preview: '{"error":"upstream unavailable (attempt 5 -> retry ~1h)"}',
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
          response_body_preview: '{"error":"upstream unavailable (attempt 6 -> retry ~6h)"}',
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
          response_body_preview: '{"error":"max attempts (7) exhausted -> dead_letter"}',
          latency_ms: 412,
          error_reason: 'http 503',
          attempted_at: minsAgoIso(1),
        },
      ],
    },
    {
      id: '66666666-6666-4666-8666-666666666603',
      organization_id: DEMO_ORG_ID,
      event_id: '77777777-7777-4777-8777-777777777703',
      event_type: 'monitor.degraded',
      endpoint_id: EP_PAGERDUTY,
      endpoint_url: 'https://events.pagerduty.com/v2/enqueue',
      status: 'retrying',
      attempt_count: 2,
      next_attempt_at: new Date(Date.now() + 24_000).toISOString(),
      last_http_status: 429,
      last_latency_ms: 145,
      is_replay: false,
      replayed_from_id: null,
      created_at: minsAgoIso(4),
      updated_at: minsAgoIso(3),
      event: {
        id: '77777777-7777-4777-8777-777777777703',
        type: 'monitor.degraded',
        payload: {
          event_id: '77777777-7777-4777-8777-777777777703',
          type: 'monitor.degraded',
          api_version: '2026-01-01',
          occurred_at: minsAgoIso(4),
          organization_id: DEMO_ORG_ID,
          environment: 'production',
          data: {
            monitor_id: MON_SEARCH,
            monitor_name: 'Search & Catalog Edge',
            latency_ms: 1840,
            degraded_ms: 1200,
          },
        },
        created_at: minsAgoIso(4),
      },
      attempts: [
        {
          id: 8,
          attempt_number: 1,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666603',
            'x-relaypulse-event': 'monitor.degraded',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 429,
          response_headers: { 'retry-after': '10' },
          response_body_preview: '{"status":"rate_limited","retry_in_sec":10}',
          latency_ms: 112,
          error_reason: 'http 429',
          attempted_at: minsAgoIso(4),
        },
        {
          id: 9,
          attempt_number: 2,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666603',
            'x-relaypulse-event': 'monitor.degraded',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 429,
          response_headers: { 'retry-after': '30' },
          response_body_preview: '{"status":"rate_limited","next_backoff":"30s +/- 20%"}',
          latency_ms: 145,
          error_reason: 'http 429',
          attempted_at: minsAgoIso(3),
        },
      ],
    },
    {
      id: '66666666-6666-4666-8666-666666666602',
      organization_id: DEMO_ORG_ID,
      event_id: '77777777-7777-4777-8777-777777777702',
      event_type: 'cert.expiring',
      endpoint_id: EP_SLACK,
      endpoint_url: 'https://hooks.slack.com/services/T04ACME/B09OPS/demo',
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
            monitor_id: MON_AUTH,
            monitor_name: 'Auth JWKS & OAuth2',
            target_url: 'https://auth.acme.dev/.well-known/jwks.json',
            days_remaining: 7,
            threshold_days: 7,
          },
        },
        created_at: daysAgoIso(1),
      },
      attempts: [
        {
          id: 10,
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
    {
      id: '66666666-6666-4666-8666-666666666604',
      organization_id: DEMO_ORG_ID,
      event_id: '77777777-7777-4777-8777-777777777704',
      event_type: 'incident.acknowledged',
      endpoint_id: EP_PAGERDUTY,
      endpoint_url: 'https://events.pagerduty.com/v2/enqueue',
      status: 'delivered',
      attempt_count: 1,
      next_attempt_at: minsAgoIso(25),
      last_http_status: 200,
      last_latency_ms: 71,
      is_replay: true,
      replayed_from_id: '66666666-6666-4666-8666-666666666600',
      created_at: minsAgoIso(25),
      updated_at: minsAgoIso(25),
      event: {
        id: '77777777-7777-4777-8777-777777777704',
        type: 'incident.acknowledged',
        payload: {
          event_id: '77777777-7777-4777-8777-777777777704',
          type: 'incident.acknowledged',
          api_version: '2026-01-01',
          occurred_at: minsAgoIso(25),
          organization_id: DEMO_ORG_ID,
          environment: 'production',
          data: {
            incident_id: '33333333-3333-4333-8333-333333333302',
            monitor_id: MON_SEARCH,
            acknowledged_by: 'oncall-sre@acme.dev',
          },
        },
        created_at: minsAgoIso(25),
      },
      attempts: [
        {
          id: 11,
          attempt_number: 1,
          request_headers: {
            'content-type': 'application/json',
            'x-relaypulse-delivery-id': '66666666-6666-4666-8666-666666666604',
            'x-relaypulse-event': 'incident.acknowledged',
            'x-relaypulse-signature': '[redacted]',
          },
          response_status: 200,
          response_headers: { 'content-type': 'application/json' },
          response_body_preview: '{"status":"accepted","replayed":true}',
          latency_ms: 71,
          error_reason: null,
          attempted_at: minsAgoIso(25),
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
            ? 'up'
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
    const base =
      monitor?.status === 'degraded'
        ? 1580
        : monitor?.status === 'down'
          ? 640
          : id === MON_AUTH
            ? 68
            : id === MON_ORDERS
              ? 94
              : 132;
    const windowMult = window === '24h' ? 1 : window === '7d' ? 7 : window === '30d' ? 30 : 90;
    const count = window === '24h' ? 12 : window === '7d' ? 7 : 15;
    const totalPerBucket = window === '24h' ? 60 : 120 * Math.max(1, Math.floor(windowMult / 7));

    const series: MetricsBucket[] = Array.from({ length: count }, (_, idx) => {
      const failed =
        monitor?.status === 'down' && idx >= count - 2
          ? Math.round(totalPerBucket * 0.45)
          : idx === 5
            ? 1
            : 0;
      const succ = totalPerBucket - failed;
      const avg = Math.round(base + Math.sin(idx * 1.1) * (base * 0.14));
      return {
        bucket:
          window === '24h'
            ? new Date(Date.now() - (count - idx) * 2 * 3_600_000).toISOString()
            : dayDate(count - 1 - idx),
        total_checks: totalPerBucket,
        successful_checks: succ,
        uptime_pct: Number(((succ / totalPerBucket) * 100).toFixed(2)),
        avg_latency_ms: avg,
        p95_latency_ms: Math.round(avg * 1.48 + idx * 3),
      };
    });

    const totalChecks = series.reduce((acc, b) => acc + b.total_checks, 0);
    const successfulChecks = series.reduce((acc, b) => acc + b.successful_checks, 0);
    const uptimePct = Number(((successfulChecks / totalChecks) * 100).toFixed(2));

    return {
      monitor_id: id,
      window,
      total_checks: totalChecks,
      successful_checks: successfulChecks,
      uptime_pct: uptimePct,
      avg_latency_ms: base,
      p50_latency_ms: Math.round(base * 0.9),
      p95_latency_ms: Math.round(base * 1.52),
      p99_latency_ms: Math.round(base * 1.88),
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
      acknowledged_by: 'demo-user@acme.dev',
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
      author_id: 'demo-user@acme.dev',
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
    const publicMonitorIds = new Set(publicMonitors.map((m) => m.id));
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
          const avg = m.status === 'degraded' ? 1580 : m.id === MON_AUTH ? 68 : 132;
          const isDegradedDay = m.status === 'degraded' && daysAgo === 0;
          const hadDip = daysAgo === 2 || daysAgo === 19 || daysAgo === 47;
          const succ = isDegradedDay ? 1320 : hadDip ? 1433 : 1440;
          return {
            day: dayDate(daysAgo),
            total_checks: 1440,
            successful_checks: succ,
            uptime_pct: Number(((succ / 1440) * 100).toFixed(2)),
            avg_latency_ms: avg,
            p95_latency_ms: Math.round(avg * 1.48),
            downtime_seconds: isDegradedDay ? 1800 : hadDip ? 420 : 0,
          };
        }),
      })),
      incidents: this.incidents
        .filter(
          (i) => publicMonitorIds.has(i.monitor_id) && i.updates.some((u) => u.is_public),
        )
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

  async patchOrg(input: { name?: string; status_page_enabled?: boolean }) {
    return {
      id: 'demo-org',
      name: input.name ?? 'Acme Corp (Demo)',
      slug: 'acme',
      status_page_enabled: input.status_page_enabled ?? true,
      created_at: new Date().toISOString(),
      role: 'owner',
    };
  }

  async getMembers() {
    return { items: [], next_cursor: null };
  }

  async addMember(input: { user_id: string; role: string }) {
    return { user_id: input.user_id, role: input.role, invited_by: null };
  }

  async patchMemberRole(userId: string, role: string) {
    return { user_id: userId, role, invited_by: null };
  }

  async removeMember(_userId: string) {
    return undefined;
  }

  async getApiKeys() {
    return { items: [] };
  }

  async createApiKey(input: { name: string; environment: string; scopes?: string[] }) {
    return {
      id: 'demo-key',
      organization_id: 'demo-org',
      environment: input.environment,
      name: input.name,
      key_prefix: 'rp_live_demo1234',
      scopes: input.scopes ?? [],
      created_by: null,
      last_used_at: null,
      revoked_at: null,
      created_at: new Date().toISOString(),
      key: 'rp_live_demo_only_not_real_secret',
    };
  }

  async revokeApiKey(_keyId: string) {
    return undefined;
  }

  async getAuditLogs() {
    return { items: [], next_cursor: null };
  }
}
