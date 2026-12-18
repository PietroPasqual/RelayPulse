import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, test } from 'vitest';
import App from './App';

beforeEach(() => {
  window.localStorage.clear();
  window.history.replaceState({}, '', '/');
});

afterEach(() => {
  cleanup();
});

describe('App shell and navigation', () => {
  test('renders brand and switches between navigation sections', () => {
    render(<App />);

    expect(screen.getByText('RelayPulse')).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Monitors' })).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Incidents' }));
    expect(screen.getByRole('heading', { name: 'Incidents' })).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Webhooks & Inspector' }));
    expect(screen.getByRole('heading', { name: 'Webhooks & Inspector' })).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Chaos Demo' }));
    expect(screen.getByRole('heading', { name: 'Chaos Demo' })).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Status Page' }));
    expect(screen.getByRole('heading', { name: 'Status Page' })).toBeInTheDocument();
  });

  test('updates org id, bearer token, and base url and persists to localStorage', () => {
    render(<App />);

    expect(screen.getByTestId('connection-status')).toHaveTextContent('unconfigured');

    const baseUrlInput = screen.getByLabelText('API Base URL');
    const orgInput = screen.getByLabelText('Org ID');
    const tokenInput = screen.getByLabelText('Bearer Token');

    fireEvent.change(baseUrlInput, { target: { value: 'https://api.relaypulse.dev' } });
    fireEvent.change(orgInput, {
      target: { value: '11111111-1111-1111-1111-111111111111' },
    });
    fireEvent.change(tokenInput, { target: { value: 'dev-token-secret' } });

    expect(screen.getByTestId('connection-status')).toHaveTextContent('ready');

    const stored = JSON.parse(window.localStorage.getItem('relaypulse.connection') || '{}');
    expect(stored).toEqual({
      baseUrl: 'https://api.relaypulse.dev',
      orgId: '11111111-1111-1111-1111-111111111111',
      token: 'dev-token-secret',
      demoMode: false,
    });
  });

  test('toggles Demo Mode ON and loads offline monitors', async () => {
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: 'Demo Mode: OFF' }));

    expect(screen.getByRole('button', { name: 'Demo Mode: ON' })).toBeInTheDocument();
    expect(screen.getByTestId('connection-status')).toHaveTextContent('demo mode');
    expect(await screen.findByText('Checkout Payment API')).toBeInTheDocument();
  });

  test('opens Status Page when initial path is /status/:slug', () => {
    window.history.replaceState({}, '', '/status/acme-cloud');
    render(<App />);

    expect(screen.getByRole('heading', { name: 'Status Page' })).toBeInTheDocument();
    expect(screen.getByText('acme-cloud')).toBeInTheDocument();
  });
});
