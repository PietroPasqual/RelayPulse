import { useState, type ReactNode } from 'react';
import {
  Activity,
  AlertTriangle,
  FlaskConical,
  Globe,
  KeyRound,
  Plug,
  Radio,
  ScrollText,
  Settings2,
  Users,
  Webhook,
} from 'lucide-react';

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
  children: ReactNode;
}

const NAV_ITEMS: Array<{ id: NavTab; label: string; icon: typeof Activity }> = [
  { id: 'monitors', label: 'Monitors', icon: Activity },
  { id: 'incidents', label: 'Incidents', icon: AlertTriangle },
  { id: 'webhooks', label: 'Webhooks & Inspector', icon: Webhook },
  { id: 'api-keys', label: 'API Keys', icon: KeyRound },
  { id: 'audit-logs', label: 'Audit Logs', icon: ScrollText },
  { id: 'org-settings', label: 'Organization', icon: Users },
  { id: 'chaos', label: 'Chaos Demo', icon: FlaskConical },
  { id: 'status', label: 'Status Page', icon: Globe },
];

export function Layout({
  activeTab,
  onSelectTab,
  settings,
  onUpdateSettings,
  hasAuthProvider = false,
  children,
}: LayoutProps) {
  const [showAdvanced, setShowAdvanced] = useState(!hasAuthProvider);
  const isDemo = Boolean(settings.demoMode);
  const isConnected = isDemo || Boolean(settings.orgId.trim() && settings.token.trim());
  const showConnectionBar = !hasAuthProvider || showAdvanced;

  return (
    <div className="app-shell">
      <aside className="sidebar" aria-label="Primary navigation">
        <div className="brand">
          <div className="brand-mark" aria-hidden="true">
            <Radio size={17} />
          </div>
          <div className="brand-text">
            <span className="brand-name">RelayPulse</span>
            <span className="brand-tag">Observability</span>
          </div>
        </div>

        <nav className="nav-list">
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon;
            const isActive = activeTab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                className={`nav-item${isActive ? ' active' : ''}`}
                aria-current={isActive ? 'page' : undefined}
                onClick={() => onSelectTab(item.id)}
              >
                <Icon size={16} aria-hidden="true" />
                <span>{item.label}</span>
              </button>
            );
          })}
        </nav>

        <div className="sidebar-footer">
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginBottom: 4 }}>
            <Plug size={13} aria-hidden="true" />
            <span className="mono" style={{ fontSize: 11 }}>
              {isDemo ? 'Offline Demo' : isConnected ? 'API Configured' : 'Needs Org & Token'}
            </span>
          </div>
          <span
            className={`badge ${isDemo ? 'badge-sky' : isConnected ? 'badge-emerald' : 'badge-amber'}`}
            data-testid="connection-status"
          >
            {isDemo ? 'demo mode' : isConnected ? 'ready' : 'unconfigured'}
          </span>
        </div>
      </aside>

      <div className="main-area">
        {hasAuthProvider && (
          <div
            style={{
              display: 'flex',
              justifyContent: 'flex-end',
              padding: '8px 24px 0',
            }}
          >
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => setShowAdvanced((prev) => !prev)}
              aria-expanded={showAdvanced}
            >
              <Settings2 size={13} aria-hidden="true" />
              {showAdvanced ? 'Ocultar configuração avançada / Demo' : 'Configuração avançada / Demo'}
            </button>
          </div>
        )}

        {showConnectionBar && (
          <header className="connection-bar" aria-label="API connection settings">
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
          </header>
        )}

        <main className="content-container">{children}</main>
      </div>
    </div>
  );
}
