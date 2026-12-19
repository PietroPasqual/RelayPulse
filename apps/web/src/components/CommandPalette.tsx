import { useEffect, useMemo, useRef, useState } from 'react';
import { Search } from 'lucide-react';
import type { NavTab } from './Layout';
import type { MonitorView, OrgSummary } from '../api/types';

export interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
  onNavigate: (tab: NavTab) => void;
  onToggleTheme: () => void;
  onOpenCreateMonitor: () => void;
  onOpenPublicStatus: () => void;
  onSelectMonitor?: (monitorId: string) => void;
  onSelectOrg?: (orgId: string) => void;
  monitors?: MonitorView[];
  orgs?: OrgSummary[];
  theme: 'dark' | 'light';
}

interface CommandItem {
  id: string;
  group: string;
  label: string;
  hint?: string;
  run: () => void;
}

const NAV_COMMANDS: Array<{ tab: NavTab; label: string }> = [
  { tab: 'monitors', label: 'Go to Monitors' },
  { tab: 'incidents', label: 'Go to Incidents' },
  { tab: 'status', label: 'Go to Status Page' },
  { tab: 'webhooks', label: 'Go to Webhooks' },
  { tab: 'api-keys', label: 'Go to API Keys' },
  { tab: 'chaos', label: 'Go to Chaos Demo' },
  { tab: 'audit-logs', label: 'Go to Audit Logs' },
  { tab: 'org-settings', label: 'Go to Organization' },
];

export function CommandPalette({
  open,
  onClose,
  onNavigate,
  onToggleTheme,
  onOpenCreateMonitor,
  onOpenPublicStatus,
  onSelectMonitor,
  onSelectOrg,
  monitors = [],
  orgs = [],
  theme,
}: CommandPaletteProps) {
  const [query, setQuery] = useState('');
  const [activeIdx, setActiveIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setActiveIdx(0);
    window.setTimeout(() => inputRef.current?.focus(), 0);
  }, [open]);

  const items = useMemo<CommandItem[]>(() => {
    const q = query.trim().toLowerCase();
    const all: CommandItem[] = [
      ...NAV_COMMANDS.map((n) => ({
        id: `nav-${n.tab}`,
        group: 'Navigation',
        label: n.label,
        run: () => {
          onNavigate(n.tab);
          onClose();
        },
      })),
      {
        id: 'act-create-monitor',
        group: 'Quick Actions',
        label: 'Create Monitor',
        run: () => {
          onOpenCreateMonitor();
          onClose();
        },
      },
      {
        id: 'act-theme',
        group: 'Quick Actions',
        label: theme === 'dark' ? 'Switch to Light Theme' : 'Switch to Dark Theme',
        run: () => {
          onToggleTheme();
          onClose();
        },
      },
      {
        id: 'act-public-status',
        group: 'Quick Actions',
        label: 'Open Public Status Page',
        run: () => {
          onOpenPublicStatus();
          onClose();
        },
      },
      ...orgs.map((o) => ({
        id: `org-${o.id}`,
        group: 'Organizations',
        label: `Switch to ${o.name}`,
        hint: o.slug,
        run: () => {
          onSelectOrg?.(o.id);
          onClose();
        },
      })),
      ...monitors.map((m) => ({
        id: `mon-${m.id}`,
        group: 'Monitors',
        label: m.name,
        hint: m.url,
        run: () => {
          onSelectMonitor?.(m.id);
          onClose();
        },
      })),
    ];

    if (!q) return all;
    return all.filter(
      (item) =>
        item.label.toLowerCase().includes(q) ||
        (item.hint?.toLowerCase().includes(q) ?? false) ||
        item.group.toLowerCase().includes(q),
    );
  }, [
    query,
    theme,
    orgs,
    monitors,
    onNavigate,
    onClose,
    onOpenCreateMonitor,
    onToggleTheme,
    onOpenPublicStatus,
    onSelectOrg,
    onSelectMonitor,
  ]);

  useEffect(() => {
    setActiveIdx(0);
  }, [query]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        onClose();
      } else if (e.key === 'ArrowDown') {
        e.preventDefault();
        setActiveIdx((prev) => (items.length === 0 ? 0 : (prev + 1) % items.length));
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        setActiveIdx((prev) => (items.length === 0 ? 0 : (prev - 1 + items.length) % items.length));
      } else if (e.key === 'Enter' && items[activeIdx]) {
        e.preventDefault();
        items[activeIdx].run();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, items, activeIdx, onClose]);

  if (!open) return null;

  const grouped: Array<{ group: string; entries: Array<{ item: CommandItem; idx: number }> }> = [];
  items.forEach((item, idx) => {
    let bucket = grouped.find((g) => g.group === item.group);
    if (!bucket) {
      bucket = { group: item.group, entries: [] };
      grouped.push(bucket);
    }
    bucket.entries.push({ item, idx });
  });

  return (
    <div
      className="cmdk-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label="Command Palette"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="cmdk-dialog">
        <div className="cmdk-input-wrap">
          <Search size={16} style={{ color: 'var(--text-muted)' }} />
          <input
            ref={inputRef}
            type="text"
            className="cmdk-input"
            placeholder="Type a command, page, or monitor…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            aria-label="Search commands"
          />
          <kbd className="mono" style={{ fontSize: 10, color: 'var(--text-muted)' }}>
            ESC
          </kbd>
        </div>

        <div className="cmdk-list">
          {grouped.length === 0 ? (
            <div className="empty-state" style={{ border: 'none', padding: '18px' }}>
              No matching commands found.
            </div>
          ) : (
            grouped.map((g) => (
              <div key={g.group}>
                <div className="cmdk-group-label">{g.group}</div>
                {g.entries.map(({ item, idx }) => (
                  <button
                    key={item.id}
                    type="button"
                    className={`cmdk-item${idx === activeIdx ? ' active' : ''}`}
                    onMouseEnter={() => setActiveIdx(idx)}
                    onClick={item.run}
                  >
                    <span>{item.label}</span>
                    {item.hint && (
                      <span
                        className="mono cell-truncate"
                        style={{ fontSize: 11, color: 'var(--text-muted)', maxWidth: 200 }}
                      >
                        {item.hint}
                      </span>
                    )}
                  </button>
                ))}
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
