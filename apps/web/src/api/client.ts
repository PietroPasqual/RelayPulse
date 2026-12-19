import type {
  ApiKeyView,
  AuditLogView,
  BulkReplayInput,
  BulkReplayResult,
  ChaosMode,
  CreateApiKeyInput,
  CreateApiKeyResponse,
  CreateMonitorInput,
  CreateWebhookInput,
  DeliveryDetailView,
  DeliveryView,
  DemoReceiverResult,
  IncidentDetail,
  IncidentUpdateView,
  IncidentView,
  MetricsWindow,
  MonitorMetrics,
  MonitorView,
  OrgMemberView,
  OrgSummary,
  PaginatedResponse,
  PatchMonitorInput,
  PatchOrgInput,
  PatchWebhookInput,
  ProblemError,
  PublicStatusView,
  RotateSecretView,
  TestWebhookResult,
  WebhookCreatedView,
  WebhookEndpointView,
} from './types';

export interface ApiClientConfig {
  baseUrl: string;
  token: string;
  orgId: string;
}

export class ApiRequestError extends Error {
  readonly status: number;
  readonly problem: ProblemError;

  constructor(problem: ProblemError) {
    super(problem.detail || problem.title || `HTTP ${problem.status}`);
    this.name = 'ApiRequestError';
    this.status = problem.status;
    this.problem = problem;
  }
}

function normalizeBaseUrl(baseUrl: string): string {
  return baseUrl.trim().replace(/\/+$/, '');
}

function buildQuery(params: Record<string, string | number | undefined | null>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== '') {
      sp.set(k, String(v));
    }
  }
  const qs = sp.toString();
  return qs ? `?${qs}` : '';
}

async function parseError(res: Response): Promise<ApiRequestError> {
  let problem: ProblemError = {
    type: 'about:blank',
    title: res.statusText || 'Request failed',
    status: res.status,
    detail: `HTTP ${res.status} ${res.statusText}`.trim(),
  };

  try {
    const text = await res.text();
    if (text) {
      const parsed = JSON.parse(text) as Partial<ProblemError>;
      if (typeof parsed === 'object' && parsed !== null) {
        problem = {
          type: parsed.type ?? problem.type,
          title: parsed.title ?? problem.title,
          status: typeof parsed.status === 'number' ? parsed.status : res.status,
          detail: parsed.detail ?? problem.detail,
        };
      }
    }
  } catch {
    // Non-JSON error body; keep fallback ProblemError
  }

  return new ApiRequestError(problem);
}

export class ApiClient {
  private readonly baseUrl: string;
  private readonly token: string;
  private readonly orgId: string;

  constructor(config: ApiClientConfig) {
    this.baseUrl = normalizeBaseUrl(config.baseUrl);
    this.token = config.token.trim();
    this.orgId = config.orgId.trim();
  }

  /** Organizations the signed-in user belongs to. Does not need an org id. */
  listOrgs(): Promise<{ items: OrgSummary[]; next_cursor: string | null }> {
    return this.request('/api/v1/orgs');
  }

  createOrg(name: string, slug: string): Promise<OrgSummary> {
    return this.request('/api/v1/orgs', {
      method: 'POST',
      body: JSON.stringify({ name, slug }),
    });
  }

  private requireOrg(): string {
    if (!this.orgId) {
      throw new ApiRequestError({
        type: 'https://relaypulse.dev/problems/bad-request',
        title: 'Bad Request',
        status: 400,
        detail: 'Organization ID is required. Set it in the connection bar.',
      });
    }
    return encodeURIComponent(this.orgId);
  }

  private async request<T>(
    path: string,
    init: RequestInit & { skipAuth?: boolean } = {},
  ): Promise<T> {
    const { skipAuth, headers: customHeaders, ...rest } = init;
    const headers = new Headers(customHeaders);
    if (!headers.has('Accept')) {
      headers.set('Accept', 'application/json');
    }
    if (rest.body && !headers.has('Content-Type')) {
      headers.set('Content-Type', 'application/json');
    }
    if (!skipAuth && this.token) {
      headers.set('Authorization', `Bearer ${this.token}`);
    }

    const res = await fetch(`${this.baseUrl}${path}`, {
      ...rest,
      headers,
    });

    if (!res.ok) {
      throw await parseError(res);
    }

    if (res.status === 204) {
      return undefined as T;
    }

    const text = await res.text();
    if (!text) {
      return undefined as T;
    }
    return JSON.parse(text) as T;
  }

  // Monitors
  getMonitors(params?: {
    env?: string;
    status?: string;
    cursor?: string;
    limit?: number;
  }): Promise<PaginatedResponse<MonitorView>> {
    const org = this.requireOrg();
    const qs = buildQuery(params ?? {});
    return this.request(`/api/v1/orgs/${org}/monitors${qs}`);
  }

  createMonitor(input: CreateMonitorInput): Promise<MonitorView> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/monitors`, {
      method: 'POST',
      body: JSON.stringify(input),
    });
  }

  patchMonitor(monitorId: string, input: PatchMonitorInput): Promise<MonitorView> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/monitors/${encodeURIComponent(monitorId)}`, {
      method: 'PATCH',
      body: JSON.stringify(input),
    });
  }

  deleteMonitor(monitorId: string): Promise<void> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/monitors/${encodeURIComponent(monitorId)}`, {
      method: 'DELETE',
    });
  }

  getMonitorMetrics(monitorId: string, window: MetricsWindow = '24h'): Promise<MonitorMetrics> {
    const org = this.requireOrg();
    const qs = buildQuery({ window });
    return this.request(
      `/api/v1/orgs/${org}/monitors/${encodeURIComponent(monitorId)}/metrics${qs}`,
    );
  }

  // Incidents
  getIncidents(params?: {
    status?: string;
    monitor_id?: string;
    cursor?: string;
    limit?: number;
  }): Promise<PaginatedResponse<IncidentView>> {
    const org = this.requireOrg();
    const qs = buildQuery(params ?? {});
    return this.request(`/api/v1/orgs/${org}/incidents${qs}`);
  }

  getIncident(incidentId: string): Promise<IncidentDetail> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/incidents/${encodeURIComponent(incidentId)}`);
  }

  ackIncident(incidentId: string): Promise<IncidentView> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/incidents/${encodeURIComponent(incidentId)}/ack`, {
      method: 'POST',
    });
  }

  postIncidentUpdate(
    incidentId: string,
    input: { message: string; is_public?: boolean },
  ): Promise<IncidentUpdateView> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/incidents/${encodeURIComponent(incidentId)}/updates`, {
      method: 'POST',
      body: JSON.stringify(input),
    });
  }

  // Webhooks
  getWebhooks(params?: {
    env?: string;
    status?: string;
    cursor?: string;
    limit?: number;
  }): Promise<PaginatedResponse<WebhookEndpointView>> {
    const org = this.requireOrg();
    const qs = buildQuery(params ?? {});
    return this.request(`/api/v1/orgs/${org}/webhooks${qs}`);
  }

  createWebhook(input: CreateWebhookInput): Promise<WebhookCreatedView> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/webhooks`, {
      method: 'POST',
      body: JSON.stringify(input),
    });
  }

  patchWebhook(endpointId: string, input: PatchWebhookInput): Promise<WebhookEndpointView> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/webhooks/${encodeURIComponent(endpointId)}`, {
      method: 'PATCH',
      body: JSON.stringify(input),
    });
  }

  deleteWebhook(endpointId: string): Promise<void> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/webhooks/${encodeURIComponent(endpointId)}`, {
      method: 'DELETE',
    });
  }

  rotateWebhookSecret(endpointId: string, graceHours = 24): Promise<RotateSecretView> {
    const org = this.requireOrg();
    return this.request(
      `/api/v1/orgs/${org}/webhooks/${encodeURIComponent(endpointId)}/rotate-secret`,
      {
        method: 'POST',
        body: JSON.stringify({ grace_hours: graceHours }),
      },
    );
  }

  testWebhook(endpointId: string): Promise<TestWebhookResult> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/webhooks/${encodeURIComponent(endpointId)}/test`, {
      method: 'POST',
    });
  }

  // Deliveries & Replay
  getDeliveries(params?: {
    status?: string;
    event_type?: string;
    endpoint_id?: string;
    cursor?: string;
    limit?: number;
  }): Promise<PaginatedResponse<DeliveryView>> {
    const org = this.requireOrg();
    const qs = buildQuery(params ?? {});
    return this.request(`/api/v1/orgs/${org}/deliveries${qs}`);
  }

  getDelivery(deliveryId: string): Promise<DeliveryDetailView> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/deliveries/${encodeURIComponent(deliveryId)}`);
  }

  replayDelivery(deliveryId: string): Promise<DeliveryView> {
    const org = this.requireOrg();
    return this.request(
      `/api/v1/orgs/${org}/deliveries/${encodeURIComponent(deliveryId)}/replay`,
      { method: 'POST' },
    );
  }

  bulkReplayDeliveries(input: BulkReplayInput): Promise<BulkReplayResult> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/deliveries/bulk-replay`, {
      method: 'POST',
      body: JSON.stringify(input),
    });
  }

  // Organization & Members
  patchOrg(input: PatchOrgInput): Promise<OrgSummary> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}`, {
      method: 'PATCH',
      body: JSON.stringify(input),
    });
  }

  getMembers(params?: {
    cursor?: string;
    limit?: number;
  }): Promise<PaginatedResponse<OrgMemberView>> {
    const org = this.requireOrg();
    const qs = buildQuery(params ?? {});
    return this.request(`/api/v1/orgs/${org}/members${qs}`);
  }

  addMember(input: { user_id: string; role: string }): Promise<OrgMemberView> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/members`, {
      method: 'POST',
      body: JSON.stringify(input),
    });
  }

  patchMemberRole(userId: string, role: string): Promise<OrgMemberView> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/members/${encodeURIComponent(userId)}`, {
      method: 'PATCH',
      body: JSON.stringify({ role }),
    });
  }

  removeMember(userId: string): Promise<void> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/members/${encodeURIComponent(userId)}`, {
      method: 'DELETE',
    });
  }

  // API Keys
  getApiKeys(): Promise<{ items: ApiKeyView[] }> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/api-keys`);
  }

  createApiKey(input: CreateApiKeyInput): Promise<CreateApiKeyResponse> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/api-keys`, {
      method: 'POST',
      body: JSON.stringify(input),
    });
  }

  revokeApiKey(keyId: string): Promise<void> {
    const org = this.requireOrg();
    return this.request(`/api/v1/orgs/${org}/api-keys/${encodeURIComponent(keyId)}`, {
      method: 'DELETE',
    });
  }

  // Audit Logs
  getAuditLogs(params?: {
    action?: string;
    resource_type?: string;
    cursor?: string;
    limit?: number;
  }): Promise<PaginatedResponse<AuditLogView>> {
    const org = this.requireOrg();
    const qs = buildQuery(params ?? {});
    return this.request(`/api/v1/orgs/${org}/audit-logs${qs}`);
  }

  // Public Status Page
  getPublicStatus(orgSlug: string): Promise<PublicStatusView> {
    return this.request(`/api/v1/public/status/${encodeURIComponent(orgSlug)}`, {
      skipAuth: true,
    });
  }

  // Demo Chaos Receiver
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
    const qs = buildQuery({ secret: options?.secret });
    const headers = new Headers(options?.headers);
    if (options?.chaosKey) {
      headers.set('X-Chaos-Key', options.chaosKey);
    }
    const method = options?.method ?? 'POST';
    const hasBody = method === 'POST' && options?.payload !== undefined;
    if (hasBody && !headers.has('Content-Type')) {
      headers.set('Content-Type', 'application/json');
    }

    const start = performance.now();
    const res = await fetch(`${this.baseUrl}/api/demo/receiver/${encodeURIComponent(mode)}${qs}`, {
      method,
      headers,
      body: hasBody ? JSON.stringify(options?.payload) : undefined,
    });
    const latencyMs = Math.round(performance.now() - start);

    let body: unknown = null;
    const text = await res.text();
    if (text) {
      try {
        body = JSON.parse(text);
      } catch {
        body = text;
      }
    }

    return {
      status: res.status,
      latencyMs,
      body,
    };
  }
}
