import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query';
import type { Session } from '@supabase/supabase-js';
import { ApiClient, ApiRequestError } from './api/client';
import { DemoApiClient } from './api/demoClient';
import type { OrgSummary } from './api/types';
import { supabase } from './auth/supabase';
import { CommandPalette } from './components/CommandPalette';
import { LoginPanel } from './components/LoginPanel';
import { Layout, type ConnectionSettings, type NavTab } from './components/Layout';
import { ToastProvider } from './components/ToastProvider';
import { ApiKeysPage } from './pages/ApiKeysPage';
import { AuditLogsPage } from './pages/AuditLogsPage';
import { ChaosPage } from './pages/ChaosPage';
import { IncidentsPage } from './pages/IncidentsPage';
import { MonitorsPage } from './pages/MonitorsPage';
import { OrgSettingsPage } from './pages/OrgSettingsPage';
import { PublicStatusPage } from './pages/PublicStatusPage';
import { WebhooksPage } from './pages/WebhooksPage';

const STORAGE_KEY = 'relaypulse.connection';
const THEME_STORAGE_KEY = 'rp_theme';

function isGitHubPagesHost(): boolean {
  return (
    typeof window !== 'undefined' &&
    window.location.hostname.endsWith('github.io') &&
    !import.meta.env.VITE_API_BASE_URL
  );
}

function isLocalhostUrl(url: string): boolean {
  return /^https?:\/\/(localhost|127\.0\.0\.1)(:\d+)?(\/|$)/i.test(url.trim());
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
    const envBaseUrl = import.meta.env.VITE_API_BASE_URL;
    let baseUrl =
      typeof parsed.baseUrl === 'string' ? parsed.baseUrl : DEFAULT_SETTINGS.baseUrl;
    if (envBaseUrl && isLocalhostUrl(baseUrl)) {
      baseUrl = DEFAULT_SETTINGS.baseUrl;
    }
    const token = !supabase && typeof parsed.token === 'string' ? parsed.token : '';
    const orgId = typeof parsed.orgId === 'string' ? parsed.orgId : '';
    let demoMode =
      typeof parsed.demoMode === 'boolean' ? parsed.demoMode : DEFAULT_SETTINGS.demoMode;
    if (isGitHubPagesHost() && !demoMode && !token.trim() && isLocalhostUrl(baseUrl)) {
      demoMode = true;
    }
    return { baseUrl, token, orgId, demoMode };
  } catch {
    return DEFAULT_SETTINGS;
  }
}

function loadTheme(): 'dark' | 'light' {
  try {
    const saved = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (saved === 'light' || saved === 'dark') return saved;
  } catch {
    // ignore
  }
  return 'dark';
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

interface WorkspaceShellProps {
  queryClient: QueryClient;
}

function WorkspaceShell({ queryClient }: WorkspaceShellProps) {
  const initialSlug = parseStatusSlug(window.location.pathname, window.location.hash);
  const [activeTab, setActiveTab] = useState<NavTab>(initialSlug ? 'status' : 'monitors');
  const [standaloneStatus, setStandaloneStatus] = useState<boolean>(Boolean(initialSlug));
  const [statusSlug, setStatusSlug] = useState<string>(initialSlug ?? 'acme');
  const [settings, setSettings] = useState<ConnectionSettings>(loadSettings);
  const [theme, setTheme] = useState<'dark' | 'light'>(loadTheme);
  const [cmdkOpen, setCmdkOpen] = useState(false);
  const [externalMonitorId, setExternalMonitorId] = useState<string | null>(null);
  const [externalCreateTrigger, setExternalCreateTrigger] = useState(0);
  const [incidentInitialStatus, setIncidentInitialStatus] = useState<string>('all');
  const [currentUser, setCurrentUser] = useState<{ id: string; email?: string | null } | null>(
    null,
  );

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, theme);
    } catch {
      // ignore
    }
  }, [theme]);

  const toggleTheme = useCallback(() => {
    setTheme((prev) => (prev === 'dark' ? 'light' : 'dark'));
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setCmdkOpen((prev) => !prev);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  useEffect(() => {
    if (activeTab === 'status' && statusSlug.trim()) {
      const targetHash = `#/status/${encodeURIComponent(statusSlug.trim())}`;
      if (window.location.hash !== targetHash) {
        window.history.replaceState(null, '', targetHash);
      }
    } else if (window.location.hash.startsWith('#/status/')) {
      window.history.replaceState(null, '', window.location.pathname + window.location.search);
    }
  }, [activeTab, statusSlug]);

  useEffect(() => {
    try {
      const toPersist: ConnectionSettings = supabase ? { ...settings, token: '' } : settings;
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(toPersist));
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
        setStandaloneStatus(true);
      }
    };
    window.addEventListener('popstate', onPopState);
    return () => window.removeEventListener('popstate', onPopState);
  }, []);

  // Supabase session -> bearer token.
  const lastUserIdRef = useRef<string | null>(null);
  const bootstrapOrgRef = useRef(false);
  const lastOrgFetchKeyRef = useRef<string | null>(null);
  const [orgs, setOrgs] = useState<OrgSummary[]>([]);
  const [orgLoading, setOrgLoading] = useState(false);
  const [orgRetryNonce, setOrgRetryNonce] = useState(0);
  const [orgError, setOrgError] = useState<string | null>(null);

  const onSessionChange = useCallback(
    (session: Session | null) => {
      if (!session) {
        lastUserIdRef.current = null;
        lastOrgFetchKeyRef.current = null;
        setCurrentUser(null);
        setOrgs([]);
        setOrgError(null);
        queryClient.clear();
        setSettings((prev) => {
          const nextOrgId = supabase ? '' : prev.orgId;
          if (!prev.token && prev.orgId === nextOrgId) return prev;
          return { ...prev, token: '', orgId: nextOrgId };
        });
        return;
      }

      setCurrentUser({ id: session.user.id, email: session.user.email });

      const switchedUser =
        lastUserIdRef.current !== null && lastUserIdRef.current !== session.user.id;
      lastUserIdRef.current = session.user.id;

      if (switchedUser) {
        lastOrgFetchKeyRef.current = null;
        setOrgs([]);
        setOrgError(null);
        queryClient.clear();
      }

      setSettings((prev) => {
        if (!switchedUser && prev.token === session.access_token && !prev.demoMode) return prev;
        return {
          ...prev,
          token: session.access_token,
          orgId: switchedUser ? '' : prev.orgId,
          demoMode: false,
        };
      });
    },
    [queryClient],
  );

  useEffect(() => {
    if (!supabase || !settings.token || bootstrapOrgRef.current) return;
    const fetchKey = `${settings.baseUrl}|${settings.token}|${orgRetryNonce}`;
    if (lastOrgFetchKeyRef.current === fetchKey) return;
    lastOrgFetchKeyRef.current = fetchKey;
    bootstrapOrgRef.current = true;
    setOrgLoading(true);
    const api = new ApiClient({ baseUrl: settings.baseUrl, token: settings.token, orgId: '' });
    (async () => {
      try {
        const { items } = await api.listOrgs();
        let nextOrgs = items;
        let orgId =
          settings.orgId && items.some((o) => o.id === settings.orgId)
            ? settings.orgId
            : items[0]?.id;
        if (!orgId) {
          const email = (await supabase?.auth.getUser())?.data.user?.email ?? 'my';
          const base = email
            .split('@')[0]
            .toLowerCase()
            .replace(/[^a-z0-9]+/g, '-')
            .replace(/^-+|-+$/g, '');
          const slug = `${base.slice(0, 24) || 'org'}-${Math.random().toString(36).slice(2, 8)}`;
          const created = await api.createOrg('My Organization', slug);
          nextOrgs = [created];
          orgId = created.id;
        }
        setOrgs(nextOrgs);
        setSettings((prev) => (prev.orgId === orgId ? prev : { ...prev, orgId }));
        setOrgError(null);
      } catch (err) {
        console.error('Failed to load organizations', err);
        const status = err instanceof ApiRequestError ? ` (HTTP ${err.status})` : '';
        setOrgError(`${err instanceof Error ? err.message : 'Unknown error'}${status}`);
      } finally {
        bootstrapOrgRef.current = false;
        setOrgLoading(false);
      }
    })();
  }, [settings.token, settings.orgId, settings.baseUrl, orgRetryNonce]);

  const currentOrg = useMemo(
    () => orgs.find((o) => o.id === settings.orgId) ?? null,
    [orgs, settings.orgId],
  );

  useEffect(() => {
    if (initialSlug) return;
    if (settings.demoMode) {
      setStatusSlug('acme');
      return;
    }
    if (currentOrg?.slug) {
      setStatusSlug(currentOrg.slug);
    }
  }, [initialSlug, settings.demoMode, currentOrg?.slug]);

  const handleRetryOrgs = useCallback(() => {
    setOrgError(null);
    setOrgRetryNonce((n) => n + 1);
  }, []);

  const handleSelectOrg = useCallback(
    (nextOrgId: string) => {
      if (!nextOrgId || nextOrgId === settings.orgId) return;
      queryClient.clear();
      setSettings((prev) => (prev.orgId === nextOrgId ? prev : { ...prev, orgId: nextOrgId }));
    },
    [queryClient, settings.orgId],
  );

  const handleCreateOrg = useCallback(
    async (name: string) => {
      const api = new ApiClient({ baseUrl: settings.baseUrl, token: settings.token, orgId: '' });
      const base = name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
      const slug = `${base.slice(0, 24) || 'org'}-${Math.random().toString(36).slice(2, 8)}`;
      try {
        const created = await api.createOrg(name, slug);
        setOrgs((prev) => [...prev, created]);
        setOrgError(null);
        queryClient.clear();
        setSettings((prev) => ({ ...prev, orgId: created.id }));
      } catch (err) {
        const status = err instanceof ApiRequestError ? ` (HTTP ${err.status})` : '';
        setOrgError(`${err instanceof Error ? err.message : 'Failed to create organization'}${status}`);
        throw err;
      }
    },
    [queryClient, settings.baseUrl, settings.token],
  );

  const demoClient = useMemo(() => new DemoApiClient(), []);
  const liveClient = useMemo(() => new ApiClient(settings), [settings]);
  const client = (settings.demoMode ? demoClient : liveClient) as unknown as ApiClient;
  const isConfigured = Boolean(settings.demoMode || settings.orgId.trim());

  const openIncidentsQuery = useQuery({
    queryKey: ['incidents', 'open-count'],
    queryFn: () => client.getIncidents({ status: 'open', limit: 100 }),
    enabled: isConfigured && !standaloneStatus,
    refetchInterval: 30_000,
  });

  const cmdkMonitorsQuery = useQuery({
    queryKey: ['monitors', 'cmdk-lookup'],
    queryFn: () => client.getMonitors({ limit: 100 }),
    enabled: isConfigured && cmdkOpen,
  });

  const openIncidentsCount = openIncidentsQuery.data?.items?.length ?? 0;

  if (standaloneStatus && activeTab === 'status') {
    return (
      <PublicStatusPage
        client={client}
        slug={statusSlug}
        onChangeSlug={setStatusSlug}
        standalone
        theme={theme}
        onToggleTheme={toggleTheme}
        onSignInClick={() => {
          setStandaloneStatus(false);
          setActiveTab('monitors');
        }}
      />
    );
  }

  return (
    <>
      <Layout
        activeTab={activeTab}
        onSelectTab={(tab) => {
          setStandaloneStatus(false);
          setIncidentInitialStatus('all');
          setActiveTab(tab);
        }}
        settings={settings}
        onUpdateSettings={setSettings}
        hasAuthProvider={Boolean(supabase)}
        orgs={orgs}
        onSelectOrg={handleSelectOrg}
        openIncidentsCount={openIncidentsCount}
        theme={theme}
        onToggleTheme={toggleTheme}
        onOpenCommandPalette={() => setCmdkOpen(true)}
      >
        <LoginPanel
          onSessionChange={onSessionChange}
          orgError={orgError}
          orgs={orgs}
          selectedOrgId={settings.orgId}
          onSelectOrg={handleSelectOrg}
          onCreateOrg={handleCreateOrg}
          onRetryOrgs={handleRetryOrgs}
          orgLoading={orgLoading}
        />

        {activeTab === 'monitors' && (
          <MonitorsPage
            client={client}
            isConfigured={isConfigured}
            openIncidentsCount={openIncidentsCount}
            onOpenIncidents={() => {
              setIncidentInitialStatus('open');
              setActiveTab('incidents');
            }}
            externalSelectedMonitorId={externalMonitorId}
            onClearExternalMonitor={() => setExternalMonitorId(null)}
            externalCreateTrigger={externalCreateTrigger}
          />
        )}

        {activeTab === 'incidents' && (
          <IncidentsPage
            key={incidentInitialStatus}
            client={client}
            isConfigured={isConfigured}
            initialStatusFilter={incidentInitialStatus}
          />
        )}

        {activeTab === 'webhooks' && (
          <WebhooksPage client={client} isConfigured={isConfigured} />
        )}

        {activeTab === 'api-keys' && (
          <ApiKeysPage client={client} isConfigured={isConfigured} />
        )}

        {activeTab === 'audit-logs' && (
          <AuditLogsPage client={client} isConfigured={isConfigured} />
        )}

        {activeTab === 'org-settings' && (
          <OrgSettingsPage
            client={client}
            isConfigured={isConfigured}
            currentOrg={currentOrg}
            currentUser={currentUser}
            onOrgUpdated={(updated) =>
              setOrgs((prev) => prev.map((o) => (o.id === updated.id ? { ...o, ...updated } : o)))
            }
            onOpenStatusPage={(slug) => {
              setStatusSlug(slug);
              setActiveTab('status');
              setStandaloneStatus(true);
            }}
          />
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

      <CommandPalette
        open={cmdkOpen}
        onClose={() => setCmdkOpen(false)}
        onNavigate={(tab) => {
          setStandaloneStatus(false);
          setActiveTab(tab);
        }}
        onToggleTheme={toggleTheme}
        onOpenCreateMonitor={() => {
          setStandaloneStatus(false);
          setActiveTab('monitors');
          setExternalCreateTrigger((n) => n + 1);
        }}
        onOpenPublicStatus={() => {
          setActiveTab('status');
          setStandaloneStatus(true);
        }}
        onSelectMonitor={(id) => {
          setStandaloneStatus(false);
          setActiveTab('monitors');
          setExternalMonitorId(id);
        }}
        onSelectOrg={handleSelectOrg}
        monitors={cmdkMonitorsQuery.data?.items ?? []}
        orgs={orgs}
        theme={theme}
      />
    </>
  );
}

export default function App() {
  const [queryClient] = useState(
    () =>
      new QueryClient({
        defaultOptions: {
          queries: {
            retry: false,
            refetchOnWindowFocus: true,
          },
        },
      }),
  );

  return (
    <QueryClientProvider client={queryClient}>
      <ToastProvider>
        <WorkspaceShell queryClient={queryClient} />
      </ToastProvider>
    </QueryClientProvider>
  );
}
