import { useEffect, useMemo, useState } from 'react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ApiClient } from './api/client';
import { DemoApiClient } from './api/demoClient';
import { Layout, type ConnectionSettings, type NavTab } from './components/Layout';
import { ChaosPage } from './pages/ChaosPage';
import { IncidentsPage } from './pages/IncidentsPage';
import { MonitorsPage } from './pages/MonitorsPage';
import { PublicStatusPage } from './pages/PublicStatusPage';
import { WebhooksPage } from './pages/WebhooksPage';

const STORAGE_KEY = 'relaypulse.connection';

function isGitHubPagesHost(): boolean {
  return (
    typeof window !== 'undefined' &&
    window.location.hostname.endsWith('github.io') &&
    !import.meta.env.VITE_API_BASE_URL
  );
}

const DEFAULT_SETTINGS: ConnectionSettings = {
  baseUrl: import.meta.env.VITE_API_BASE_URL ?? 'http://localhost:8080',
  token: '',
  orgId: '',
  demoMode: isGitHubPagesHost(),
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
      demoMode:
        typeof parsed.demoMode === 'boolean' ? parsed.demoMode : DEFAULT_SETTINGS.demoMode,
    };
  } catch {
    return DEFAULT_SETTINGS;
  }
}

function parseStatusSlug(pathname: string, hash = ''): string | null {
  const base = (import.meta.env.BASE_URL ?? '/').replace(/\/+$/, '');
  const stripped = base && pathname.startsWith(base) ? pathname.slice(base.length) : pathname;
  const normalized = stripped.startsWith('/') ? stripped : `/${stripped}`;
  const pathMatch = normalized.match(/^\/status\/([^/]+)\/?$/);
  if (pathMatch) return decodeURIComponent(pathMatch[1]);
  const hashMatch = hash.match(/^#\/?status\/([^/]+)\/?$/);
  return hashMatch ? decodeURIComponent(hashMatch[1]) : null;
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

  const initialSlug = parseStatusSlug(window.location.pathname, window.location.hash);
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
      const slug = parseStatusSlug(window.location.pathname, window.location.hash);
      if (slug) {
        setStatusSlug(slug);
        setActiveTab('status');
      }
    };
    window.addEventListener('popstate', onPopState);
    return () => window.removeEventListener('popstate', onPopState);
  }, []);

  const demoClient = useMemo(() => new DemoApiClient(), []);
  const liveClient = useMemo(() => new ApiClient(settings), [settings]);
  const client = (settings.demoMode ? demoClient : liveClient) as unknown as ApiClient;
  const isConfigured = Boolean(settings.demoMode || settings.orgId.trim());

  return (
    <QueryClientProvider client={queryClient}>
      <Layout
        activeTab={activeTab}
        onSelectTab={setActiveTab}
        settings={settings}
        onUpdateSettings={setSettings}
      >
        {activeTab === 'monitors' && (
          <MonitorsPage client={client} isConfigured={isConfigured} />
        )}

        {activeTab === 'incidents' && (
          <IncidentsPage client={client} isConfigured={isConfigured} />
        )}

        {activeTab === 'webhooks' && (
          <WebhooksPage client={client} isConfigured={isConfigured} />
        )}

        {activeTab === 'chaos' && (
          <ChaosPage client={client} baseUrl={settings.baseUrl} />
        )}

        {activeTab === 'status' && (
          <PublicStatusPage
            client={client}
            slug={statusSlug}
            onChangeSlug={setStatusSlug}
          />
        )}
      </Layout>
    </QueryClientProvider>
  );
}
