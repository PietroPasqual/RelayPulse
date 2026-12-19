import { useEffect, useState, type ReactNode } from 'react';
import {
  Activity,
  AlertTriangle,
  FlaskConical,
  Globe,
  KeyRound,
  Moon,
  MoreHorizontal,
  PanelLeftClose,
  PanelLeftOpen,
  Plug,
  Radio,
  ScrollText,
  Search,
  Settings2,
  Sun,
  Users,
  Webhook,
} from 'lucide-react';
import type { OrgSummary } from '../api/types';
import { useIsMobile } from '../hooks/useIsMobile';
import { DetailDrawer } from './DetailDrawer';

export type NavTab =
  | 'monitors'
  | 'incidents'
  | 'webhooks'
  | 'api-keys'
  | 'audit-logs'
  | 'org-settings'
  | 'chaos'
  | 'status';

export interface ConnectionSettings {
  baseUrl: string;
  token: string;
  orgId: string;
  demoMode?: boolean;
}

interface LayoutProps {
  activeTab: NavTab;
  onSelectTab: (tab: NavTab) => void;
  settings: ConnectionSettings;
  onUpdateSettings: (next: ConnectionSettings) => void;
  hasAuthProvider?: boolean;
  orgs?: OrgSummary[];
  onSelectOrg?: (orgId: string) => void;
  openIncidentsCount?: number;
  theme?: 'dark' | 'light';
  onToggleTheme?: () => void;
  onOpenCommandPalette?: () => void;
  children: ReactNode;
}

interface NavItemDef {
  id: NavTab;
  label: string;
  icon: typeof Activity;
}

const NAV_SECTIONS: Array<{ label: string; items: NavItemDef[] }> = [
  {
    label: 'Observability',
    items: [
      { id: 'monitors', label: 'Monitors', icon: Activity },
      { id: 'incidents', label: 'Incidents', icon: AlertTriangle },
      { id: 'status', label: 'Status Page', icon: Globe },
    ],
  },
  {
    label: 'Integrations',
    items: [
      { id: 'webhooks', label: 'Webhooks', icon: Webhook },
      { id: 'api-keys', label: 'API Keys', icon: KeyRound },
      { id: 'chaos', label: 'Chaos Demo', icon: FlaskConical },
    ],
  },
  {
    label: 'Workspace',
    items: [
      { id: 'audit-logs', label: 'Audit Logs', icon: ScrollText },
      { id: 'org-settings', label: 'Organization', icon: Users },
    ],
  },
];

const MORE_ITEMS: NavItemDef[] = [
  { id: 'api-keys', label: 'API Keys', icon: KeyRound },
  { id: 'audit-logs', label: 'Audit Logs', icon: ScrollText },
  { id: 'org-settings', label: 'Organization', icon: Users },
  { id: 'chaos', label: 'Chaos Demo', icon: FlaskConical },
];

const TAB_TITLES: Record<NavTab, string> = {
  monitors: 'Monitors',
  incidents: 'Incidents',
  status: 'Status Page',
  webhooks: 'Webhooks & Inspector',
  'api-keys': 'API Keys',
  'audit-logs': 'Audit Logs',
  'org-settings': 'Organization & Members',
  chaos: 'Chaos Demo',
};

const SIDEBAR_STORAGE_KEY = 'rp_sidebar_collapsed';

export function Layout({
  activeTab,
  onSelectTab,
  settings,
  onUpdateSettings,
  hasAuthProvider = false,
  orgs = [],
  onSelectOrg,
  openIncidentsCount = 0,
  theme = 'dark',
  onToggleTheme,
  onOpenCommandPalette,
  children,
}: LayoutProps) {
  const isMobile = useIsMobile(860);
  const [showAdvanced, setShowAdvanced] = useState(!hasAuthProvider);
  const [collapsed, setCollapsed] = useState<boolean>(() => {
    try {
      return window.localStorage.getItem(SIDEBAR_STORAGE_KEY) === '1';
    } catch {
      return false;
    }
  });
  const [moreOpen, setMoreOpen] = useState(false);

  useEffect(() => {
    try {
      window.localStorage.setItem(SIDEBAR_STORAGE_KEY, collapsed ? '1' : '0');
    } catch {
      // Ignore storage errors
    }
  }, [collapsed]);

  const isDemo = Boolean(settings.demoMode);
  const isConnected = isDemo || Boolean(settings.orgId.trim() && settings.token.trim());
  const showConnectionBar = !hasAuthProvider || showAdvanced;
  const isMoreActive = MORE_ITEMS.some((i) => i.id === activeTab);

  return (
    <div className="app-shell">
      <aside
        className={`sidebar${collapsed ? ' collapsed' : ''}`}
        aria-label="Primary navigation"
      >
        <div className="brand">
          <div className="brand-mark" aria-hidden="true">
            <Radio size={17} />
          </div>
          {!collapsed && (
            <div className="brand-text">
              <span className="brand-name">RelayPulse</span>
              <span className="brand-tag">Observability</span>
            </div>
          )}
        </div>

        <nav className="nav-sections">
          {NAV_SECTIONS.map((section) => (
            <div key={section.label} className="nav-section">
              {!collapsed && <div className="nav-section-label">{section.label}</div>}
              <div className="nav-list">
                {section.items.map((item) => {
                  const Icon = item.icon;
                  const isActive = activeTab === item.id;
                  const showIncidentBadge = item.id === 'incidents' && openIncidentsCount > 0;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      className={`nav-item${isActive ? ' active' : ''}`}
                      aria-current={isActive ? 'page' : undefined}
                      title={collapsed ? item.label : undefined}
                      onClick={() => onSelectTab(item.id)}
                    >
                      <Icon size={16} aria-hidden="true" />
                      {!collapsed && <span>{item.label}</span>}
                      {showIncidentBadge &&
                        (collapsed ? (
                          <span className="nav-badge-dot" aria-label={`${openIncidentsCount} open`} />
                        ) : (
                          <span className="nav-badge-count">{openIncidentsCount}</span>
                        ))}
                    </button>
                  );
                })}
              </div>
            </div>
          ))}
        </nav>

        <div className="sidebar-footer">
          {!collapsed && (
            <div className="sidebar-status-box">
              <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginBottom: 4 }}>
                <Plug size={13} aria-hidden="true" />
                <span className="mono" style={{ fontSize: 11 }}>
                  {isDemo
                    ? 'Offline Demo'
                    : isConnected
                      ? 'API Configured'
                      : 'Needs Org & Token'}
                </span>
              </div>
              <span
                className={`badge ${isDemo ? 'badge-sky' : isConnected ? 'badge-emerald' : 'badge-amber'}`}
                data-testid="connection-status"
              >
                {isDemo ? 'demo mode' : isConnected ? 'ready' : 'unconfigured'}
              </span>
            </div>
          )}

          <button
            type="button"
            className="sidebar-collapse-btn"
            onClick={() => setCollapsed((prev) => !prev)}
            aria-label={collapsed ? 'Expand sidebar' : 'Collapse sidebar'}
            title={collapsed ? 'Expand sidebar' : 'Collapse sidebar'}
          >
            {collapsed ? <PanelLeftOpen size={15} /> : <PanelLeftClose size={15} />}
            {!collapsed && <span>Collapse</span>}
          </button>
        </div>
      </aside>

      <div className="main-area">
        <header className="topbar" aria-label="Workspace toolbar">
          <div className="topbar-left">
            {isMobile ? (
              <div className="topbar-brand-mobile">
                <div className="brand-mark" style={{ width: 26, height: 26 }} aria-hidden="true">
                  <Radio size={14} />
                </div>
                <span className="brand-name" style={{ fontSize: 14 }}>
                  RelayPulse
                </span>
              </div>
            ) : (
              <span className="topbar-page-title">{TAB_TITLES[activeTab]}</span>
            )}
          </div>

          <div className="topbar-right">
            {orgs.length > 0 && onSelectOrg && (
              <select
                className="select topbar-org-select"
                aria-label="Active organization"
                value={settings.orgId}
                onChange={(e) => onSelectOrg(e.target.value)}
              >
                {orgs.map((org) => (
                  <option key={org.id} value={org.id}>
                    {org.name}
                  </option>
                ))}
              </select>
            )}

            {onOpenCommandPalette && (
              <button
                type="button"
                className="topbar-cmdk"
                onClick={onOpenCommandPalette}
                aria-label="Open command palette"
              >
                <Search size={13} aria-hidden="true" />
                <span>Search…</span>
                <kbd>⌘K</kbd>
              </button>
            )}

            {onToggleTheme && (
              <button
                type="button"
                className="btn btn-sm btn-icon"
                onClick={onToggleTheme}
                aria-label={theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme'}
                title={theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme'}
              >
                {theme === 'dark' ? <Sun size={15} /> : <Moon size={15} />}
              </button>
            )}

            {hasAuthProvider && (
              <button
                type="button"
                className="btn btn-sm btn-icon"
                onClick={() => setShowAdvanced((prev) => !prev)}
                aria-expanded={showAdvanced}
                aria-label={showAdvanced ? 'Hide Advanced / Demo' : 'Advanced / Demo'}
                title={showAdvanced ? 'Hide Advanced / Demo' : 'Advanced / Demo'}
              >
                <Settings2 size={15} aria-hidden="true" />
              </button>
            )}
          </div>
        </header>

        {showConnectionBar && (
          <div className="connection-bar" aria-label="API connection settings">
            <div className="connection-field">
              <label htmlFor="conn-base-url">API Base URL</label>
              <input
                id="conn-base-url"
                className="input"
                type="url"
                placeholder="http://localhost:8080"
                disabled={isDemo}
                value={settings.baseUrl}
                onChange={(e) =>
                  onUpdateSettings({ ...settings, baseUrl: e.target.value })
                }
              />
            </div>

            <div className="connection-field">
              <label htmlFor="conn-org-id">Org ID</label>
              <input
                id="conn-org-id"
                className="input"
                type="text"
                placeholder="00000000-0000-0000-0000-000000000000"
                disabled={isDemo}
                value={settings.orgId}
                onChange={(e) =>
                  onUpdateSettings({ ...settings, orgId: e.target.value })
                }
              />
            </div>

            <div className="connection-field">
              <label htmlFor="conn-token">Bearer Token</label>
              <input
                id="conn-token"
                className="input"
                type="password"
                placeholder="dev-token-..."
                disabled={isDemo}
                value={settings.token}
                onChange={(e) =>
                  onUpdateSettings({ ...settings, token: e.target.value })
                }
              />
            </div>

            <div style={{ display: 'flex', alignItems: 'flex-end' }}>
              <button
                type="button"
                className={`btn ${isDemo ? 'btn-primary' : 'btn-secondary'}`}
                onClick={() => onUpdateSettings({ ...settings, demoMode: !isDemo })}
              >
                {isDemo ? 'Demo Mode: ON' : 'Demo Mode: OFF'}
              </button>
            </div>
          </div>
        )}

        <main className="content-container">{children}</main>
      </div>

      {/* Mobile Fixed Bottom Navigation */}
      {isMobile && (
        <nav className="bottom-nav" aria-label="Mobile navigation">
        <button
          type="button"
          className={`bottom-nav-item${activeTab === 'monitors' ? ' active' : ''}`}
          aria-current={activeTab === 'monitors' ? 'page' : undefined}
          onClick={() => onSelectTab('monitors')}
        >
          <Activity size={19} />
          <span>Monitors</span>
        </button>
        <button
          type="button"
          className={`bottom-nav-item${activeTab === 'incidents' ? ' active' : ''}`}
          aria-current={activeTab === 'incidents' ? 'page' : undefined}
          onClick={() => onSelectTab('incidents')}
        >
          <AlertTriangle size={19} />
          <span>Incidents</span>
          {openIncidentsCount > 0 && <span className="bottom-nav-dot" />}
        </button>
        <button
          type="button"
          className={`bottom-nav-item${activeTab === 'webhooks' ? ' active' : ''}`}
          aria-current={activeTab === 'webhooks' ? 'page' : undefined}
          onClick={() => onSelectTab('webhooks')}
        >
          <Webhook size={19} />
          <span>Webhooks</span>
        </button>
        <button
          type="button"
          className={`bottom-nav-item${activeTab === 'status' ? ' active' : ''}`}
          aria-current={activeTab === 'status' ? 'page' : undefined}
          onClick={() => onSelectTab('status')}
        >
          <Globe size={19} />
          <span>Status</span>
        </button>
        <button
          type="button"
          className={`bottom-nav-item${isMoreActive || moreOpen ? ' active' : ''}`}
          onClick={() => setMoreOpen(true)}
        >
          <MoreHorizontal size={19} />
          <span>More</span>
        </button>
      </nav>
      )}

      <DetailDrawer open={moreOpen} title="More" onClose={() => setMoreOpen(false)}>
        <div className="more-sheet-list">
          {MORE_ITEMS.map((item) => {
            const Icon = item.icon;
            const isActive = activeTab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                className={`nav-item${isActive ? ' active' : ''}`}
                onClick={() => {
                  onSelectTab(item.id);
                  setMoreOpen(false);
                }}
              >
                <Icon size={17} />
                <span>{item.label}</span>
              </button>
            );
          })}
          <button
            type="button"
            className="nav-item"
            onClick={() => {
              setShowAdvanced((prev) => !prev);
              setMoreOpen(false);
            }}
          >
            <Settings2 size={17} />
            <span>Connection / Demo Mode</span>
          </button>
        </div>
      </DetailDrawer>
    </div>
  );
}
