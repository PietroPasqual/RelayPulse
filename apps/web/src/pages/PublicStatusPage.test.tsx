import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, test, vi } from 'vitest';
import type { ApiClient } from '../api/client';
import type { PublicStatusView } from '../api/types';
import { PublicStatusPage } from './PublicStatusPage';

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

const SAMPLE_PUBLIC_STATUS: PublicStatusView = {
  organization: {
    name: 'Acme Cloud',
    slug: 'acme',
  },
  overall_status: 'degraded',
  monitors: [
    {
      id: 'mon-1',
      name: 'Checkout API',
      status: 'degraded',
      environment: 'production',
      last_checked_at: '2026-12-18T14:10:00Z',
      days: [
        {
          day: '2026-12-16',
          total_checks: 100,
          successful_checks: 100,
          uptime_pct: 100,
          avg_latency_ms: 42,
          p95_latency_ms: 88,
          downtime_seconds: 0,
        },
        {
          day: '2026-12-17',
          total_checks: 100,
          successful_checks: 97,
          uptime_pct: 97.0,
          avg_latency_ms: 210,
          p95_latency_ms: 600,
          downtime_seconds: 180,
        },
        {
          day: '2026-12-18',
          total_checks: 100,
          successful_checks: 80,
          uptime_pct: 80.0,
          avg_latency_ms: 400,
          p95_latency_ms: 1200,
          downtime_seconds: 1200,
        },
      ],
    },
  ],
  incidents: [
    {
      id: 'inc-1',
      monitor_id: 'mon-1',
      status: 'acknowledged',
      severity: 'major',
      opened_at: '2026-12-18T13:50:00Z',
      acknowledged_at: '2026-12-18T13:55:00Z',
      resolved_at: null,
      mttr_seconds: null,
      root_cause: 'Elevated upstream latency in us-east-1',
      updates: [
        {
          id: 'upd-1',
          message: 'We are investigating elevated 5xx errors on Checkout API.',
          created_at: '2026-12-18T13:56:00Z',
        },
      ],
    },
  ],
};

describe('PublicStatusPage', () => {
  test('renders global status banner, 90-day uptime bars with tooltips, and incident timeline', async () => {
    const getPublicStatus = vi.fn().mockResolvedValue(SAMPLE_PUBLIC_STATUS);
    const mockClient = { getPublicStatus } as unknown as ApiClient;

    renderWithQuery(<PublicStatusPage client={mockClient} slug="acme" />);

    await waitFor(() => {
      expect(getPublicStatus).toHaveBeenCalledWith('acme');
    });

    expect(await screen.findByText('Partial Degradation')).toBeInTheDocument();
    expect(screen.getByText('Checkout API')).toBeInTheDocument();

    const barsList = screen.getByRole('list', { name: 'Checkout API 90-day uptime bars' });
    const bars = barsList.querySelectorAll('.uptime-bar');
    expect(bars.length).toBe(90);

    // Check color-coded bars and tooltips
    const emeraldBar = screen.getByTitle(
      '2026-12-16: 100.00% uptime (100/100 checks, 0s downtime)',
    );
    expect(emeraldBar).toHaveClass('uptime-bar-emerald');

    const amberBar = screen.getByTitle(
      '2026-12-17: 97.00% uptime (97/100 checks, 180s downtime)',
    );
    expect(amberBar).toHaveClass('uptime-bar-amber');

    const roseBar = screen.getByTitle(
      '2026-12-18: 80.00% uptime (80/100 checks, 1200s downtime)',
    );
    expect(roseBar).toHaveClass('uptime-bar-rose');

    // Incident & public update timeline
    expect(screen.getByText('Elevated upstream latency in us-east-1')).toBeInTheDocument();
    expect(
      screen.getByText('We are investigating elevated 5xx errors on Checkout API.'),
    ).toBeInTheDocument();
  });

  test('allows loading another slug and renders operational banner', async () => {
    const getPublicStatus = vi.fn().mockResolvedValue({
      ...SAMPLE_PUBLIC_STATUS,
      organization: { name: 'Beta Corp', slug: 'beta' },
      overall_status: 'operational',
      incidents: [],
    });
    const onChangeSlug = vi.fn();
    const mockClient = { getPublicStatus } as unknown as ApiClient;

    renderWithQuery(
      <PublicStatusPage client={mockClient} slug="acme" onChangeSlug={onChangeSlug} />,
    );

    expect(await screen.findByText('All Systems Operational')).toBeInTheDocument();
    expect(screen.getByText('No recent public incidents.')).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Slug'), { target: { value: 'beta' } });
    fireEvent.click(screen.getByRole('button', { name: /Load/i }));

    await waitFor(() => {
      expect(getPublicStatus).toHaveBeenCalledWith('beta');
      expect(onChangeSlug).toHaveBeenCalledWith('beta');
    });
  });

  test('renders Partial Degradation banner for backend partial_degradation status', async () => {
    const getPublicStatus = vi.fn().mockResolvedValue({
      ...SAMPLE_PUBLIC_STATUS,
      overall_status: 'partial_degradation',
    });
    const mockClient = { getPublicStatus } as unknown as ApiClient;

    renderWithQuery(<PublicStatusPage client={mockClient} slug="acme" />);

    expect(await screen.findByText('Partial Degradation')).toBeInTheDocument();
  });
});
