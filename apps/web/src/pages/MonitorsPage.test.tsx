import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, test, vi } from 'vitest';
import { ApiClient, ApiRequestError } from '../api/client';
import type { MonitorMetrics, MonitorView } from '../api/types';
import { MonitorsPage } from './MonitorsPage';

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

const SAMPLE_MONITOR: MonitorView = {
  id: 'mon-1',
  organization_id: 'org-1',
  environment: 'production',
  name: 'Checkout API',
  url: 'https://checkout.example.com/health',
  method: 'GET',
  header_names: [],
  body: null,
  interval_sec: 60,
  timeout_ms: 5000,
  expected_status_min: 200,
  expected_status_max: 299,
  expect_body_contains: null,
  expect_json_pointer: null,
  expect_json_value: null,
  degraded_ms: 1500,
  degraded_threshold: 2,
  failure_threshold: 3,
  recovery_threshold: 2,
  status: 'up',
  consecutive_failures: 0,
  consecutive_successes: 12,
  consecutive_degraded: 0,
  next_check_at: '2026-12-18T15:10:00Z',
  last_checked_at: '2026-12-18T15:09:00Z',
  is_public: true,
  created_by: null,
  created_at: '2026-12-18T10:00:00Z',
  updated_at: '2026-12-18T15:09:00Z',
};

const SAMPLE_METRICS: MonitorMetrics = {
  monitor_id: 'mon-1',
  window: '24h',
  total_checks: 120,
  successful_checks: 119,
  uptime_pct: 99.17,
  avg_latency_ms: 142,
  p50_latency_ms: 130,
  p95_latency_ms: 280,
  p99_latency_ms: 410,
  series: [
    {
      bucket: '2026-12-18T13:00:00Z',
      total_checks: 60,
      successful_checks: 60,
      uptime_pct: 100,
      avg_latency_ms: 135,
      p95_latency_ms: 240,
    },
    {
      bucket: '2026-12-18T14:00:00Z',
      total_checks: 60,
      successful_checks: 59,
      uptime_pct: 98.33,
      avg_latency_ms: 149,
      p95_latency_ms: 310,
    },
  ],
};

describe('MonitorsPage', () => {
  test('renders monitor list and displays metrics + LatencyChart on selection', async () => {
    const getMonitors = vi.fn().mockResolvedValue({
      items: [SAMPLE_MONITOR],
      next_cursor: null,
    });
    const getMonitorMetrics = vi.fn().mockResolvedValue(SAMPLE_METRICS);
    const patchMonitor = vi.fn().mockResolvedValue({ ...SAMPLE_MONITOR, status: 'paused' });
    const deleteMonitor = vi.fn().mockResolvedValue(undefined);

    const mockClient = {
      getMonitors,
      getMonitorMetrics,
      patchMonitor,
      deleteMonitor,
    } as unknown as ApiClient;

    renderWithQuery(<MonitorsPage client={mockClient} />);

    expect(await screen.findByText('Checkout API')).toBeInTheDocument();
    expect(within(screen.getByRole('table')).getByText('up')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Metrics/i }));

    await waitFor(() => {
      expect(getMonitorMetrics).toHaveBeenCalledWith('mon-1', '24h');
    });

    expect(await screen.findByText('99.17%')).toBeInTheDocument();
    expect(screen.getByText('130 ms')).toBeInTheDocument();
    expect(screen.getByText('280 ms')).toBeInTheDocument();
    expect(screen.getByText('410 ms')).toBeInTheDocument();
    expect(screen.getByText('120')).toBeInTheDocument();
    expect(screen.getByTestId('latency-chart')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: '7d' }));
    await waitFor(() => {
      expect(getMonitorMetrics).toHaveBeenCalledWith('mon-1', '7d');
    });

    fireEvent.click(screen.getByRole('button', { name: /^Pause$/i }));
    await waitFor(() => {
      expect(patchMonitor).toHaveBeenCalledWith('mon-1', { status: 'paused' });
    });

    fireEvent.click(screen.getByRole('button', { name: /Delete Checkout API/i }));
    fireEvent.click(screen.getByRole('button', { name: /Confirm Delete Checkout API/i }));
    await waitFor(() => {
      expect(deleteMonitor).toHaveBeenCalledWith('mon-1');
    });
  });

  test('submits create monitor form with custom headers and shows RFC 7807 error on failure', async () => {
    const getMonitors = vi.fn().mockResolvedValue({ items: [], next_cursor: null });
    const createMonitor = vi
      .fn()
      .mockRejectedValueOnce(
        new ApiRequestError({
          type: 'https://relaypulse.dev/problems/validation',
          title: 'Validation Error',
          status: 422,
          detail: 'url must use http or https',
        }),
      )
      .mockResolvedValueOnce(SAMPLE_MONITOR);
    const getMonitorMetrics = vi.fn().mockResolvedValue(SAMPLE_METRICS);

    const mockClient = {
      getMonitors,
      createMonitor,
      getMonitorMetrics,
    } as unknown as ApiClient;

    renderWithQuery(<MonitorsPage client={mockClient} />);

    fireEvent.click(screen.getByRole('button', { name: /New Monitor/i }));

    fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Auth Service' } });
    fireEvent.change(screen.getByLabelText('URL'), {
      target: { value: 'https://auth.example.com/health' },
    });
    fireEvent.change(screen.getByLabelText('Environment', { selector: '#mon-env' }), {
      target: { value: 'staging' },
    });
    fireEvent.change(screen.getByLabelText('Interval (sec)'), { target: { value: '30' } });

    fireEvent.click(screen.getByRole('button', { name: /Add Header/i }));
    fireEvent.change(screen.getByLabelText('Header key 1'), {
      target: { value: 'X-Api-Key' },
    });
    fireEvent.change(screen.getByLabelText('Header value 1'), {
      target: { value: 'secret-123' },
    });

    fireEvent.click(screen.getByRole('button', { name: /Create Monitor/i }));

    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Validation Error (422): url must use http or https',
    );

    fireEvent.click(screen.getByRole('button', { name: /Create Monitor/i }));

    await waitFor(() => {
      expect(createMonitor).toHaveBeenLastCalledWith({
        name: 'Auth Service',
        url: 'https://auth.example.com/health',
        environment: 'staging',
        method: 'GET',
        interval_sec: 30,
        degraded_ms: 1500,
        is_public: true,
        headers: { 'X-Api-Key': 'secret-123' },
      });
    });
  });
});
