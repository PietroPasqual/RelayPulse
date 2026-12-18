import { useEffect, useMemo, useState } from 'react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ApiClient } from './api/client';
import { Layout, type ConnectionSettings, type NavTab } from './components/Layout';

const STORAGE_KEY = 'relaypulse.connection';

const DEFAULT_SETTINGS: ConnectionSettings = {
  baseUrl: import.meta.env.VITE_API_BASE_URL ?? 'http://localhost:8080',
  token: '',
  orgId: '',
};

function loadSettings(): ConnectionSettings {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT_SETTINGS;
    const parsed = JSON.parse(raw) as Partial<ConnectionSettings>;
    return {
      baseUrl: typeof parsed.baseUrl === 'string' ? parsed.baseUrl : DEFAULT_SETTINGS.baseUrl,
      token: typeof parsed.token === 'string' ? parsed.token : '',
      orgId: typeof parsed.orgId === 'string' ? parsed.orgId : '',
    };
  } catch {
    return DEFAULT_SETTINGS;
  }
}

function parseStatusSlug(pathname: string): string | null {
  const match = pathname.match(/^\/status\/([^/]+)\/?$/);
  return match ? decodeURIComponent(match[1]) : null;
}

export default function App() {
  const [queryClient] = useState(
    () =>
      new QueryClient({
        defaultOptions: {
          queries: {
            retry: false,
            refetchOnWindowFocus: false,
          },
        },
      }),
  );

  const initialSlug = parseStatusSlug(window.location.pathname);
  const [activeTab, setActiveTab] = useState<NavTab>(initialSlug ? 'status' : 'monitors');
  const [statusSlug, setStatusSlug] = useState<string>(initialSlug ?? 'acme');
  const [settings, setSettings] = useState<ConnectionSettings>(loadSettings);

  useEffect(() => {
    try {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
    } catch {
      // Ignore storage quota / private mode errors
    }
  }, [settings]);

  useEffect(() => {
    const onPopState = () => {
      const slug = parseStatusSlug(window.location.pathname);
      if (slug) {
        setStatusSlug(slug);
        setActiveTab('status');
      }
    };
    window.addEventListener('popstate', onPopState);
    return () => window.removeEventListener('popstate', onPopState);
  }, []);

  const client = useMemo(() => new ApiClient(settings), [settings]);
  // Keep client reference ready for child pages in Tasks 5 & 6
  void client;

  return (
    <QueryClientProvider client={queryClient}>
      <Layout
        activeTab={activeTab}
        onSelectTab={setActiveTab}
        settings={settings}
        onUpdateSettings={setSettings}
      >
        {activeTab === 'monitors' && (
          <section aria-label="Monitors">
            <div className="page-header">
              <div>
                <h1 className="page-title">Monitors</h1>
                <p className="page-subtitle">
                  HTTP uptime checks, latency percentiles, and SLA metrics.
                </p>
              </div>
            </div>
            <div className="card">
              <p className="card-title">Monitors Overview</p>
              <p style={{ margin: 0, color: 'var(--text-secondary)' }}>
                Configure your Org ID and Bearer Token above to inspect and manage monitors.
              </p>
            </div>
          </section>
        )}

        {activeTab === 'incidents' && (
          <section aria-label="Incidents">
            <div className="page-header">
              <div>
                <h1 className="page-title">Incidents</h1>
                <p className="page-subtitle">
                  Active outages, acknowledgements, and timeline updates.
                </p>
              </div>
            </div>
            <div className="card">
              <p className="card-title">Incident Timeline</p>
              <p style={{ margin: 0, color: 'var(--text-secondary)' }}>
                Track open, acknowledged, and resolved incidents with MTTR metrics.
              </p>
            </div>
          </section>
        )}

        {activeTab === 'webhooks' && (
          <section aria-label="Webhooks & Inspector">
            <div className="page-header">
              <div>
                <h1 className="page-title">Webhooks &amp; Inspector</h1>
                <p className="page-subtitle">
                  Signed event endpoints, delivery attempts, and single or bulk replay.
                </p>
              </div>
            </div>
            <div className="card">
              <p className="card-title">Endpoints &amp; Deliveries</p>
              <p style={{ margin: 0, color: 'var(--text-secondary)' }}>
                Manage webhook subscriptions, rotate HMAC secrets, and replay dead-lettered deliveries.
              </p>
            </div>
          </section>
        )}

        {activeTab === 'chaos' && (
          <section aria-label="Chaos Demo">
            <div className="page-header">
              <div>
                <h1 className="page-title">Chaos Demo</h1>
                <p className="page-subtitle">
                  Test live webhook delivery behavior against healthy, flaky, slow, and down receivers.
                </p>
              </div>
            </div>
            <div className="card">
              <p className="card-title">Interactive Chaos Receiver</p>
              <p style={{ margin: 0, color: 'var(--text-secondary)' }}>
                Exercise <code className="mono">/api/demo/receiver/{'{mode}'}</code> modes directly from the browser.
              </p>
            </div>
          </section>
        )}

        {activeTab === 'status' && (
          <section aria-label="Status Page">
            <div className="page-header">
              <div>
                <h1 className="page-title">Status Page</h1>
                <p className="page-subtitle">
                  Public 90-day uptime bars and incident updates for{' '}
                  <code className="mono">/status/{statusSlug}</code>.
                </p>
              </div>
            </div>
            <div className="card">
              <p className="card-title">Public Status Preview</p>
              <p style={{ margin: 0, color: 'var(--text-secondary)' }}>
                Viewing status slug: <code className="mono">{statusSlug}</code>
              </p>
            </div>
          </section>
        )}
      </Layout>
    </QueryClientProvider>
  );
}
