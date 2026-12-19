export type Env = 'production' | 'staging' | 'development';

export type MonitorStatus = 'active' | 'degraded' | 'down' | 'paused';
export type IncidentStatus = 'open' | 'acknowledged' | 'resolved';
export type IncidentSeverity = 'minor' | 'major' | 'critical';
export type WebhookStatus = 'active' | 'paused' | 'auto_disabled';
export type DeliveryStatus = 'pending' | 'processing' | 'delivered' | 'retrying' | 'dead_letter';
export type MetricsWindow = '24h' | '7d' | '30d' | '90d';
export type ChaosMode = 'healthy' | 'flaky' | 'slow' | 'down';

export interface ProblemError {
  type: string;
  title: string;
  status: number;
  detail: string;
}

export interface PaginatedResponse<T> {
  items: T[];
  next_cursor: string | null;
}

export interface MonitorView {
  id: string;
  organization_id: string;
  environment: Env | string;
  name: string;
  url: string;
  method: string;
  header_names: string[];
  body: string | null;
  interval_sec: number;
  timeout_ms: number;
  expected_status_min: number;
  expected_status_max: number;
  expect_body_contains: string | null;
  expect_json_pointer: string | null;
  expect_json_value: string | null;
  degraded_ms: number;
  degraded_threshold: number;
  failure_threshold: number;
  recovery_threshold: number;
  status: MonitorStatus | string;
  consecutive_failures: number;
  consecutive_successes: number;
  consecutive_degraded: number;
  next_check_at: string;
  last_checked_at: string | null;
  is_public: boolean;
  created_by: string | null;
  created_at: string;
  updated_at: string;
}

export interface CreateMonitorInput {
  name: string;
  url: string;
  environment: Env;
  method?: string;
  headers?: Record<string, string>;
  body?: string;
  interval_sec: number;
  timeout_ms?: number;
  expected_status_min?: number;
  expected_status_max?: number;
  expect_body_contains?: string;
  expect_json_pointer?: string;
  expect_json_value?: string;
  degraded_ms?: number;
  degraded_threshold?: number;
  failure_threshold?: number;
  recovery_threshold?: number;
  is_public?: boolean;
}

export interface PatchMonitorInput {
  name?: string;
  url?: string;
  method?: string;
  headers?: Record<string, string>;
  body?: string;
  interval_sec?: number;
  timeout_ms?: number;
  expected_status_min?: number;
  expected_status_max?: number;
  expect_body_contains?: string;
  expect_json_pointer?: string;
  expect_json_value?: string;
  degraded_ms?: number;
  degraded_threshold?: number;
  failure_threshold?: number;
  recovery_threshold?: number;
  is_public?: boolean;
  status?: 'paused' | 'active';
}

export interface MetricsBucket {
  bucket: string;
  total_checks: number;
  successful_checks: number;
  uptime_pct: number | null;
  avg_latency_ms: number | null;
  p95_latency_ms: number | null;
}

export interface MonitorMetrics {
  monitor_id: string;
  window: MetricsWindow | string;
  total_checks: number;
  successful_checks: number;
  uptime_pct: number | null;
  avg_latency_ms: number | null;
  p50_latency_ms: number | null;
  p95_latency_ms: number | null;
  p99_latency_ms: number | null;
  series: MetricsBucket[];
}

export interface IncidentView {
  id: string;
  organization_id: string;
  monitor_id: string;
  status: IncidentStatus | string;
  severity: IncidentSeverity | string;
  opened_at: string;
  acknowledged_at: string | null;
  acknowledged_by: string | null;
  resolved_at: string | null;
  mttr_seconds: number | null;
  root_cause: string | null;
}

export interface IncidentUpdateView {
  id: string;
  incident_id: string;
  organization_id: string;
  author_id: string | null;
  message: string;
  is_public: boolean;
  created_at: string;
}

export interface IncidentDetail extends IncidentView {
  updates: IncidentUpdateView[];
}

export interface WebhookEndpointView {
  id: string;
  organization_id: string;
  environment: Env | string;
  url: string;
  subscribed_events: string[];
  status: WebhookStatus | string;
  consecutive_dlq_count: number;
  last_dlq_at: string | null;
  secret_grace_until: string | null;
  created_at: string;
  updated_at: string;
}

export interface WebhookCreatedView extends WebhookEndpointView {
  secret: string;
}

export interface CreateWebhookInput {
  environment: Env;
  url: string;
  subscribed_events: string[];
}

export interface PatchWebhookInput {
  url?: string;
  subscribed_events?: string[];
  status?: 'active' | 'paused';
}

export interface RotateSecretView {
  secret: string;
  secret_grace_until: string;
}

export interface TestWebhookResult {
  event_id: string;
  delivery_id: string;
}

export interface DeliveryView {
  id: string;
  organization_id: string;
  event_id: string;
  endpoint_id: string;
  event_type: string;
  endpoint_url: string;
  status: DeliveryStatus | string;
  attempt_count: number;
  next_attempt_at: string;
  last_http_status: number | null;
  last_latency_ms: number | null;
  is_replay: boolean;
  replayed_from_id: string | null;
  created_at: string;
  updated_at: string;
}

export interface DeliveryEventView {
  id: string;
  type: string;
  payload: unknown;
  created_at: string;
}

export interface DeliveryAttemptView {
  id: number;
  attempt_number: number;
  request_headers: Record<string, unknown>;
  response_status: number | null;
  response_headers: Record<string, unknown> | null;
  response_body_preview: string | null;
  latency_ms: number | null;
  error_reason: string | null;
  attempted_at: string;
}

export interface DeliveryDetailView extends DeliveryView {
  event: DeliveryEventView;
  attempts: DeliveryAttemptView[];
}

export interface BulkReplayInput {
  endpoint_id?: string;
  event_type?: string;
  since_hours?: number;
}

export interface BulkReplayResult {
  enqueued_count: number;
  delivery_ids: string[];
}

export interface PublicOrganization {
  name: string;
  slug: string;
}

export interface PublicRollupDay {
  day: string;
  total_checks: number;
  successful_checks: number;
  uptime_pct: number | null;
  avg_latency_ms: number | null;
  p95_latency_ms: number | null;
  downtime_seconds: number;
}

export interface PublicMonitor {
  id: string;
  name: string;
  status: string;
  environment: string;
  last_checked_at: string | null;
  days: PublicRollupDay[];
}

export interface PublicIncidentUpdate {
  id: string;
  message: string;
  created_at: string;
}

export interface PublicIncident {
  id: string;
  monitor_id: string;
  status: string;
  severity: string;
  opened_at: string;
  acknowledged_at: string | null;
  resolved_at: string | null;
  mttr_seconds: number | null;
  root_cause: string | null;
  updates: PublicIncidentUpdate[];
}

export interface PublicStatusView {
  organization: PublicOrganization;
  overall_status: 'operational' | 'partial_degradation' | 'degraded' | 'major_outage' | string;
  monitors: PublicMonitor[];
  incidents: PublicIncident[];
}

export interface DemoReceiverResult {
  status: number;
  latencyMs: number;
  body: unknown;
}

export interface OrgSummary {
  id: string;
  name: string;
  slug: string;
  status_page_enabled: boolean;
  created_at: string;
  role?: string;
}

export interface PatchOrgInput {
  name?: string;
  status_page_enabled?: boolean;
}

export type Role = 'owner' | 'admin' | 'developer' | 'viewer';

export interface OrgMemberView {
  user_id: string;
  role: Role | string;
  invited_by: string | null;
}

export interface ApiKeyView {
  id: string;
  organization_id: string;
  environment: Env | string;
  name: string;
  key_prefix: string;
  scopes: string[];
  created_by: string | null;
  last_used_at: string | null;
  revoked_at: string | null;
  created_at: string;
}

export interface CreateApiKeyInput {
  name: string;
  environment: Env;
  scopes?: string[];
}

export interface CreateApiKeyResponse extends ApiKeyView {
  key: string;
}

export interface AuditLogView {
  id: number;
  organization_id: string;
  actor_id: string | null;
  actor_type: string;
  action: string;
  resource_type: string;
  resource_id: string;
  ip_address: string | null;
  before_state: unknown;
  after_state: unknown;
  created_at: string;
}
