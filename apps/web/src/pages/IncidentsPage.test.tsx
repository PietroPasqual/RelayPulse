import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, test, vi } from 'vitest';
import type { ApiClient } from '../api/client';
import type { IncidentDetail, IncidentView } from '../api/types';
import { IncidentsPage } from './IncidentsPage';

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

const SAMPLE_INCIDENT: IncidentView = {
  id: 'inc-1',
  organization_id: 'org-1',
  monitor_id: 'mon-1',
  status: 'open',
  severity: 'critical',
  opened_at: '2026-12-18T14:00:00Z',
  acknowledged_at: null,
  acknowledged_by: null,
  resolved_at: null,
  mttr_seconds: null,
  root_cause: 'HTTP 503 upstream timeout',
};

const SAMPLE_DETAIL: IncidentDetail = {
  ...SAMPLE_INCIDENT,
  updates: [
    {
      id: 'upd-1',
      incident_id: 'inc-1',
      organization_id: 'org-1',
      author_id: 'usr-1',
      message: 'Automated alert triggered after 3 consecutive failures.',
      is_public: false,
      created_at: '2026-12-18T14:00:05Z',
    },
    {
      id: 'upd-2',
      incident_id: 'inc-1',
      organization_id: 'org-1',
      author_id: 'usr-2',
      message: 'Investigating degraded database pool.',
      is_public: true,
      created_at: '2026-12-18T14:05:00Z',
    },
  ],
};

describe('IncidentsPage', () => {
  test('lists incidents, inspects detail timeline, acknowledges, and posts update', async () => {
    const getIncidents = vi.fn().mockResolvedValue({
      items: [SAMPLE_INCIDENT],
      next_cursor: null,
    });
    const getIncident = vi.fn().mockResolvedValue(SAMPLE_DETAIL);
    const ackIncident = vi.fn().mockResolvedValue({
      ...SAMPLE_INCIDENT,
      status: 'acknowledged',
    });
    const postIncidentUpdate = vi.fn().mockResolvedValue({
      id: 'upd-3',
      incident_id: 'inc-1',
      organization_id: 'org-1',
      author_id: 'usr-2',
      message: 'Failover completed.',
      is_public: true,
      created_at: '2026-12-18T14:10:00Z',
    });

    const mockClient = {
      getIncidents,
      getIncident,
      ackIncident,
      postIncidentUpdate,
    } as unknown as ApiClient;

    renderWithQuery(<IncidentsPage client={mockClient} />);

    expect(await screen.findByText('HTTP 503 upstream timeout')).toBeInTheDocument();
    expect(screen.getByText('mon-1')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Inspect' }));

    await waitFor(() => {
      expect(getIncident).toHaveBeenCalledWith('inc-1');
    });

    expect(
      await screen.findByText('Automated alert triggered after 3 consecutive failures.'),
    ).toBeInTheDocument();
    expect(screen.getByText('internal')).toBeInTheDocument();
    expect(screen.getByText('public')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Acknowledge/i }));
    await waitFor(() => {
      expect(ackIncident).toHaveBeenCalledWith('inc-1');
    });

    fireEvent.change(screen.getByLabelText('Message'), {
      target: { value: 'Failover completed.' },
    });
    fireEvent.click(screen.getByRole('button', { name: /Post Update/i }));

    await waitFor(() => {
      expect(postIncidentUpdate).toHaveBeenCalledWith('inc-1', {
        message: 'Failover completed.',
        is_public: true,
      });
    });

    fireEvent.change(screen.getByLabelText('Status'), {
      target: { value: 'resolved' },
    });
    await waitFor(() => {
      expect(getIncidents).toHaveBeenCalledWith({ status: 'resolved' });
    });
  });
});
