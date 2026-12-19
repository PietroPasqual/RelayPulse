import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, test, vi } from 'vitest';
import type { ApiClient } from '../api/client';
import type {
  DeliveryDetailView,
  DeliveryView,
  WebhookCreatedView,
  WebhookEndpointView,
} from '../api/types';
import { WebhooksPage } from './WebhooksPage';

afterEach(() => {
  cleanup();
});

function renderWithQuery(ui: React.ReactElement) {
  const qc = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  return render(<QueryClientProvider client={qc}>{ui}</QueryClientProvider>);
}

const SAMPLE_WEBHOOK: WebhookEndpointView = {
  id: 'wh-1',
  organization_id: 'org-1',
  environment: 'production',
  url: 'https://hooks.example.com/relay',
  subscribed_events: ['incident.opened', 'webhook.test'],
  status: 'auto_disabled',
  consecutive_dlq_count: 5,
  last_dlq_at: '2026-12-18T14:00:00Z',
  secret_grace_until: null,
  created_at: '2026-12-18T12:00:00Z',
  updated_at: '2026-12-18T14:00:00Z',
};

const SAMPLE_DELIVERY: DeliveryView = {
  id: 'del-1',
  organization_id: 'org-1',
  event_id: 'evt-1',
  endpoint_id: 'wh-1',
  event_type: 'incident.opened',
  endpoint_url: 'https://hooks.example.com/relay',
  status: 'dead_letter',
  attempt_count: 3,
  next_attempt_at: '2026-12-18T14:05:00Z',
  last_http_status: 503,
  last_latency_ms: 142,
  is_replay: false,
  replayed_from_id: null,
  created_at: '2026-12-18T14:00:00Z',
  updated_at: '2026-12-18T14:05:00Z',
};

const SAMPLE_DELIVERY_DETAIL: DeliveryDetailView = {
  ...SAMPLE_DELIVERY,
  event: {
    id: 'evt-1',
    type: 'incident.opened',
    payload: { incident_id: 'inc-99', severity: 'critical' },
    created_at: '2026-12-18T14:00:00Z',
  },
  attempts: [
    {
      id: 1,
      attempt_number: 1,
      request_headers: { 'X-RelayPulse-Signature': 'sha256=***' },
      response_status: 503,
      response_headers: { 'content-type': 'application/json' },
      response_body_preview: '{"error":"upstream overloaded"}',
      latency_ms: 142,
      error_reason: 'HTTP 503 Service Unavailable',
      attempted_at: '2026-12-18T14:00:01Z',
    },
  ],
};

describe('WebhooksPage', () => {
  test('creates webhook with one-time secret, rotates secret, tests, and re-enables', async () => {
    const getWebhooks = vi.fn().mockResolvedValue({
      items: [SAMPLE_WEBHOOK],
      next_cursor: null,
    });
    const getDeliveries = vi.fn().mockResolvedValue({
      items: [],
      next_cursor: null,
    });
    const createdWebhook: WebhookCreatedView = {
      ...SAMPLE_WEBHOOK,
      id: 'wh-2',
      url: 'https://new.example.com/hook',
      status: 'active',
      secret: 'whsec_live_super_secret_123',
    };
    const createWebhook = vi.fn().mockResolvedValue(createdWebhook);
    const rotateWebhookSecret = vi.fn().mockResolvedValue({
      secret: 'whsec_rotated_secret_456',
      secret_grace_until: '2026-12-19T14:00:00Z',
    });
    const testWebhook = vi.fn().mockResolvedValue({
      event_id: 'evt-test-1',
      delivery_id: 'del-test-1',
    });
    const patchWebhook = vi.fn().mockResolvedValue({
      ...SAMPLE_WEBHOOK,
      status: 'active',
    });
    const deleteWebhook = vi.fn().mockResolvedValue(undefined);

    const mockClient = {
      getWebhooks,
      getDeliveries,
      createWebhook,
      rotateWebhookSecret,
      testWebhook,
      patchWebhook,
      deleteWebhook,
    } as unknown as ApiClient;

    renderWithQuery(<WebhooksPage client={mockClient} />);

    expect(await screen.findByText('https://hooks.example.com/relay')).toBeInTheDocument();
    expect(screen.getByText('auto_disabled')).toBeInTheDocument();

    // Open create form and submit
    fireEvent.click(screen.getByRole('button', { name: /New Webhook/i }));
    fireEvent.change(screen.getByLabelText('Endpoint URL'), {
      target: { value: 'https://new.example.com/hook' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Create Endpoint' }));

    await waitFor(() => {
      expect(createWebhook).toHaveBeenCalledWith({
        environment: 'production',
        url: 'https://new.example.com/hook',
        subscribed_events: ['incident.opened', 'incident.resolved', 'webhook.test'],
      });
    });

    expect(await screen.findByTestId('webhook-secret-value')).toHaveTextContent(
      'whsec_live_super_secret_123',
    );

    // Rotate secret
    fireEvent.click(screen.getByRole('button', { name: /Rotate Secret/i }));
    await waitFor(() => {
      expect(rotateWebhookSecret).toHaveBeenCalledWith('wh-1');
    });
    expect(await screen.findByTestId('webhook-secret-value')).toHaveTextContent(
      'whsec_rotated_secret_456',
    );

    // Test webhook
    fireEvent.click(screen.getByRole('button', { name: /^Test$/i }));
    await waitFor(() => {
      expect(testWebhook).toHaveBeenCalledWith('wh-1');
    });

    // Re-enable auto_disabled webhook
    fireEvent.click(screen.getByRole('button', { name: /Re-enable/i }));
    await waitFor(() => {
      expect(patchWebhook).toHaveBeenCalledWith('wh-1', { status: 'active' });
    });

    // Delete webhook (two-click confirmation)
    fireEvent.click(screen.getByRole('button', { name: /Delete https:\/\/hooks\.example\.com\/relay/i }));
    fireEvent.click(screen.getByRole('button', { name: /Confirm Delete https:\/\/hooks\.example\.com\/relay/i }));
    await waitFor(() => {
      expect(deleteWebhook).toHaveBeenCalledWith('wh-1');
    });
  });

  test('inspects delivery attempts and triggers single and bulk replay', async () => {
    const getWebhooks = vi.fn().mockResolvedValue({
      items: [SAMPLE_WEBHOOK],
      next_cursor: null,
    });
    const getDeliveries = vi.fn().mockResolvedValue({
      items: [SAMPLE_DELIVERY],
      next_cursor: null,
    });
    const getDelivery = vi.fn().mockResolvedValue(SAMPLE_DELIVERY_DETAIL);
    const replayDelivery = vi.fn().mockResolvedValue({
      ...SAMPLE_DELIVERY,
      id: 'del-replay-1',
      status: 'pending',
      is_replay: true,
      replayed_from_id: 'del-1',
    });
    const bulkReplayDeliveries = vi.fn().mockResolvedValue({
      enqueued_count: 4,
      delivery_ids: ['d1', 'd2', 'd3', 'd4'],
    });

    const mockClient = {
      getWebhooks,
      getDeliveries,
      getDelivery,
      replayDelivery,
      bulkReplayDeliveries,
    } as unknown as ApiClient;

    renderWithQuery(<WebhooksPage client={mockClient} />);

    const inspectBtn = await screen.findByRole('button', { name: 'Inspect' });
    fireEvent.click(inspectBtn);

    await waitFor(() => {
      expect(getDelivery).toHaveBeenCalledWith('del-1');
    });

    expect(await screen.findByText(/"incident_id": "inc-99"/)).toBeInTheDocument();
    expect(screen.getByText('Attempt #1')).toBeInTheDocument();
    expect(screen.getByText('HTTP 503 Service Unavailable')).toBeInTheDocument();
    expect(screen.getByText('{"error":"upstream overloaded"}')).toBeInTheDocument();

    // Single replay
    fireEvent.click(screen.getByRole('button', { name: /Replay Delivery/i }));
    await waitFor(() => {
      expect(replayDelivery).toHaveBeenCalledWith('del-1');
    });

    // Filter + bulk replay
    fireEvent.change(screen.getByLabelText('Event Type'), {
      target: { value: 'incident.opened' },
    });
    await waitFor(() => {
      expect(getDeliveries).toHaveBeenCalledWith({
        status: undefined,
        event_type: 'incident.opened',
      });
    });

    fireEvent.click(screen.getByRole('button', { name: /Bulk Replay Dead-Letter/i }));
    await waitFor(() => {
      expect(bulkReplayDeliveries).toHaveBeenCalledWith({
        event_type: 'incident.opened',
      });
    });
    expect(
      await screen.findByText(/Bulk replay enqueued 4 dead-letter deliveries/i),
    ).toBeInTheDocument();
  });

  test('filters deliveries by processing status and renders processing badge', async () => {
    const processingDelivery: DeliveryView = {
      ...SAMPLE_DELIVERY,
      id: 'del-proc-1',
      status: 'processing',
    };
    const getWebhooks = vi.fn().mockResolvedValue({
      items: [SAMPLE_WEBHOOK],
      next_cursor: null,
    });
    const getDeliveries = vi.fn().mockResolvedValue({
      items: [processingDelivery],
      next_cursor: null,
    });
    const mockClient = {
      getWebhooks,
      getDeliveries,
    } as unknown as ApiClient;

    renderWithQuery(<WebhooksPage client={mockClient} />);

    const statusSelect = await screen.findByLabelText('Status');
    fireEvent.change(statusSelect, { target: { value: 'processing' } });

    await waitFor(() => {
      expect(getDeliveries).toHaveBeenCalledWith({
        status: 'processing',
        event_type: undefined,
      });
    });

    const badge = await screen.findByText('processing', { selector: 'span.badge' });
    expect(badge).toHaveClass('badge-sky');
  });
});
