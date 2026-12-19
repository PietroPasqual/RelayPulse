import { useEffect, useState, type FormEvent } from 'react';
import { useQuery } from '@tanstack/react-query';
import { AlertTriangle, CheckCircle2, Search, XCircle } from 'lucide-react';
import { ApiClient, ApiRequestError } from '../api/client';
import type { PublicRollupDay } from '../api/types';

interface PublicStatusPageProps {
  client: ApiClient;
  slug: string;
  onChangeSlug?: (slug: string) => void;
}

const TOTAL_DAYS = 90;

function globalBannerConfig(overallStatus: string): {
  label: string;
  className: string;
  Icon: typeof CheckCircle2;
} {
  switch (overallStatus) {
    case 'operational':
      return {
        label: 'All Systems Operational',
        className: 'status-banner-operational',
        Icon: CheckCircle2,
      };
    case 'partial_degradation':
    case 'degraded':
      return {
        label: 'Partial Degradation',
        className: 'status-banner-degraded',
        Icon: AlertTriangle,
      };
    case 'major_outage':
      return {
        label: 'Major Outage',
        className: 'status-banner-outage',
        Icon: XCircle,
      };
    default:
      return {
        label: overallStatus,
        className: 'status-banner-degraded',
        Icon: AlertTriangle,
      };
  }
}

function monitorStatusBadge(status: string): string {
  switch (status) {
    case 'up':
    case 'active':
      return 'badge-emerald';
    case 'degraded':
      return 'badge-amber';
    case 'down':
      return 'badge-rose';
    default:
      return 'badge-zinc';
  }
}

function incidentStatusBadge(status: string): string {
  switch (status) {
    case 'open':
      return 'badge-rose';
    case 'acknowledged':
      return 'badge-amber';
    case 'resolved':
      return 'badge-emerald';
    default:
      return 'badge-zinc';
  }
}

function severityBadge(severity: string): string {
  switch (severity) {
    case 'critical':
      return 'badge-rose';
    case 'major':
      return 'badge-amber';
    case 'minor':
    default:
      return 'badge-sky';
  }
}

function dayBarClass(day: PublicRollupDay | null): string {
  if (!day || day.total_checks === 0 || day.uptime_pct === null) {
    return 'uptime-bar-muted';
  }
  if (day.uptime_pct >= 99.9) return 'uptime-bar-emerald';
  if (day.uptime_pct >= 95) return 'uptime-bar-amber';
  return 'uptime-bar-rose';
}

function dayTooltip(day: PublicRollupDay | null): string {
  if (!day || day.total_checks === 0 || day.uptime_pct === null) {
    return day ? `${day.day}: No checks recorded` : 'No data';
  }
  return `${day.day}: ${day.uptime_pct.toFixed(2)}% uptime (${day.successful_checks}/${day.total_checks} checks, ${day.downtime_seconds}s downtime)`;
}

function computeOverallUptime(days: PublicRollupDay[]): string {
  let total = 0;
  let success = 0;
  for (const d of days) {
    total += d.total_checks;
    success += d.successful_checks;
  }
  if (total === 0) return '—';
  return `${((success / total) * 100).toFixed(2)}%`;
}

function formatError(err: unknown): string {
  if (err instanceof ApiRequestError) {
    return `${err.problem.title} (${err.status}): ${err.problem.detail}`;
  }
  if (err instanceof Error) return err.message;
  return 'Failed to load public status page.';
}

function formatTimestamp(iso: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString();
}

export function PublicStatusPage({ client, slug, onChangeSlug }: PublicStatusPageProps) {
  const [slugInput, setSlugInput] = useState(slug);
  const [activeSlug, setActiveSlug] = useState(slug);

  useEffect(() => {
    setSlugInput(slug);
    setActiveSlug(slug);
  }, [slug]);

  const statusQuery = useQuery({
    queryKey: ['public-status', activeSlug],
    queryFn: () => client.getPublicStatus(activeSlug),
    enabled: Boolean(activeSlug.trim()),
    refetchInterval: 30_000,
  });

  function handleLoadSubmit(e: FormEvent) {
    e.preventDefault();
    const next = slugInput.trim();
    if (!next) return;
    setActiveSlug(next);
    onChangeSlug?.(next);
  }

  const data = statusQuery.data;
  const banner = data ? globalBannerConfig(data.overall_status) : null;

  return (
    <section aria-label="Status Page">
      <div className="page-header">
        <div>
          <h1 className="page-title">Status Page</h1>
          <p className="page-subtitle">
            Public 90-day uptime bars and incident updates for slug{' '}
            <code className="mono">{activeSlug}</code>.
          </p>
        </div>

        <form
          onSubmit={handleLoadSubmit}
          style={{ display: 'flex', alignItems: 'center', gap: 8 }}
        >
          <label htmlFor="status-slug-input" className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
            Slug
          </label>
          <input
            id="status-slug-input"
            className="input"
            style={{ width: 180 }}
            value={slugInput}
            onChange={(e) => setSlugInput(e.target.value)}
            placeholder="acme"
          />
          <button type="submit" className="btn">
            <Search size={14} />
            Load
          </button>
        </form>
      </div>

      {statusQuery.isLoading && (
        <div className="empty-state">Loading public status for {activeSlug}…</div>
      )}

      {statusQuery.isError && (
        <div className="alert-error" role="alert">
          {formatError(statusQuery.error)}
        </div>
      )}

      {data && banner && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 18 }}>
          {/* Global Status Banner */}
          <div className={`status-banner ${banner.className}`} role="status">
            <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
              <banner.Icon size={20} />
              <div>
                <div style={{ fontWeight: 600, fontSize: 16 }}>{banner.label}</div>
                <div style={{ fontSize: 12.5, opacity: 0.85 }}>
                  {data.organization.name} (<code className="mono">{data.organization.slug}</code>)
                </div>
              </div>
            </div>
            <div className="mono" style={{ fontSize: 12, opacity: 0.85 }}>
              {data.monitors.length} public monitor{data.monitors.length === 1 ? '' : 's'}
            </div>
          </div>

          {/* Public Monitors & 90-Day Uptime Bars */}
          <div className="card">
            <p className="card-title">Monitors — 90-Day Uptime</p>
            {data.monitors.length === 0 ? (
              <div className="empty-state">No public monitors published for this organization.</div>
            ) : (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
                {data.monitors.map((mon) => {
                  const recentDays = mon.days.slice(-TOTAL_DAYS);
                  const padCount = Math.max(0, TOTAL_DAYS - recentDays.length);
                  const slots: Array<PublicRollupDay | null> = [
                    ...Array.from({ length: padCount }, () => null),
                    ...recentDays,
                  ];

                  return (
                    <div
                      key={mon.id}
                      style={{
                        padding: '14px',
                        borderRadius: 'var(--radius-md)',
                        background: 'var(--bg-elevated)',
                        border: '1px solid var(--border-subtle)',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 10,
                      }}
                    >
                      <div
                        style={{
                          display: 'flex',
                          flexWrap: 'wrap',
                          justifyContent: 'space-between',
                          alignItems: 'center',
                          gap: 8,
                        }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                          <strong>{mon.name}</strong>
                          <span className="badge badge-zinc">{mon.environment}</span>
                          <span className={`badge ${monitorStatusBadge(mon.status)}`}>
                            {mon.status}
                          </span>
                        </div>
                        <div className="mono" style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                          90d uptime: <strong>{computeOverallUptime(mon.days)}</strong>
                        </div>
                      </div>

                      <div
                        className="uptime-bars"
                        role="list"
                        aria-label={`${mon.name} 90-day uptime bars`}
                      >
                        {slots.map((day, idx) => {
                          const tip = dayTooltip(day);
                          return (
                            <div
                              key={day ? day.day : `empty-${idx}`}
                              role="listitem"
                              className={`uptime-bar ${dayBarClass(day)}`}
                              title={tip}
                              aria-label={tip}
                            />
                          );
                        })}
                      </div>

                      <div
                        className="mono"
                        style={{
                          display: 'flex',
                          justifyContent: 'space-between',
                          fontSize: 11,
                          color: 'var(--text-muted)',
                        }}
                      >
                        <span>90 days ago</span>
                        <span>Today</span>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          {/* Public Incidents & Timeline */}
          <div className="card">
            <p className="card-title">Recent Public Incidents</p>
            {data.incidents.length === 0 ? (
              <div className="empty-state">No recent public incidents.</div>
            ) : (
              <div className="timeline">
                {data.incidents.map((inc) => (
                  <div key={inc.id} className="timeline-item">
                    <div
                      style={{
                        display: 'flex',
                        flexWrap: 'wrap',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                        gap: 8,
                        marginBottom: 8,
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                        <span className={`badge ${incidentStatusBadge(inc.status)}`}>
                          {inc.status}
                        </span>
                        <span className={`badge ${severityBadge(inc.severity)}`}>
                          {inc.severity}
                        </span>
                        <strong>{inc.root_cause || 'Service Incident'}</strong>
                      </div>
                      <span className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                        Opened {formatTimestamp(inc.opened_at)}
                        {inc.resolved_at && ` · Resolved ${formatTimestamp(inc.resolved_at)}`}
                      </span>
                    </div>

                    {inc.updates.length > 0 && (
                      <div
                        style={{
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 6,
                          paddingLeft: 12,
                          borderLeft: '2px solid var(--border-default)',
                          marginTop: 8,
                        }}
                      >
                        {inc.updates.map((upd) => (
                          <div key={upd.id} style={{ fontSize: 13 }}>
                            <span
                              className="mono"
                              style={{ fontSize: 11, color: 'var(--text-muted)', marginRight: 8 }}
                            >
                              {formatTimestamp(upd.created_at)}
                            </span>
                            <span>{upd.message}</span>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
