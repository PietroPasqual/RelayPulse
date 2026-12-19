import { useState } from 'react';
import type { MetricsBucket } from '../api/types';

interface LatencyChartProps {
  series: MetricsBucket[];
  height?: number;
  degradedThresholdMs?: number;
}

function formatBucketLabel(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function formatMs(value: number | null): string {
  if (value === null || !Number.isFinite(value)) return '—';
  return `${Math.round(value)} ms`;
}

function formatPct(value: number | null): string {
  if (value === null || !Number.isFinite(value)) return '—';
  return `${value.toFixed(2)}%`;
}

export function LatencyChart({ series, height = 220, degradedThresholdMs }: LatencyChartProps) {
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);

  if (!series || series.length === 0) {
    return (
      <div className="empty-state" data-testid="latency-chart-empty">
        No check buckets recorded for this window yet.
      </div>
    );
  }

  const width = 720;
  const padLeft = 48;
  const padRight = 16;
  const padTop = 16;
  const padBottom = 28;
  const plotW = width - padLeft - padRight;
  const plotH = height - padTop - padBottom;

  const latencyValues = series
    .flatMap((b) => [b.avg_latency_ms, b.p95_latency_ms])
    .filter((v): v is number => v !== null && Number.isFinite(v) && v >= 0);

  const maxLatency = Math.max(100, ...latencyValues, 1) * 1.1;

  const xFor = (idx: number): number => {
    if (series.length === 1) return padLeft + plotW / 2;
    return padLeft + (idx / (series.length - 1)) * plotW;
  };

  const yForLatency = (ms: number): number => {
    const ratio = Math.min(1, Math.max(0, ms / maxLatency));
    return padTop + plotH - ratio * plotH;
  };

  const buildPolylinePoints = (
    getter: (b: MetricsBucket) => number | null,
  ): Array<{ x: number; y: number; idx: number }> => {
    const pts: Array<{ x: number; y: number; idx: number }> = [];
    series.forEach((b, idx) => {
      const val = getter(b);
      if (val !== null && Number.isFinite(val)) {
        pts.push({ x: xFor(idx), y: yForLatency(val), idx });
      }
    });
    return pts;
  };

  const avgPoints = buildPolylinePoints((b) => b.avg_latency_ms);
  const p95Points = buildPolylinePoints((b) => b.p95_latency_ms);

  const avgPath =
    avgPoints.length > 0
      ? avgPoints.map((p, i) => `${i === 0 ? 'M' : 'L'} ${p.x.toFixed(1)} ${p.y.toFixed(1)}`).join(' ')
      : '';

  const areaPath =
    avgPoints.length > 1
      ? `${avgPath} L ${avgPoints[avgPoints.length - 1].x.toFixed(1)} ${(padTop + plotH).toFixed(1)} L ${avgPoints[0].x.toFixed(1)} ${(padTop + plotH).toFixed(1)} Z`
      : '';

  const p95Path =
    p95Points.length > 0
      ? p95Points.map((p, i) => `${i === 0 ? 'M' : 'L'} ${p.x.toFixed(1)} ${p.y.toFixed(1)}`).join(' ')
      : '';

  const barSlot = plotW / Math.max(series.length, 1);
  const barWidth = Math.max(4, Math.min(18, barSlot * 0.55));

  const activeIdx =
    hoveredIdx !== null && hoveredIdx >= 0 && hoveredIdx < series.length
      ? hoveredIdx
      : series.length - 1;
  const activeBucket = series[activeIdx];

  const gridTicks = [0, 0.5, 1];
  const showThresholdLine =
    typeof degradedThresholdMs === 'number' &&
    Number.isFinite(degradedThresholdMs) &&
    degradedThresholdMs > 0 &&
    degradedThresholdMs <= maxLatency;
  const thresholdY = showThresholdLine ? yForLatency(degradedThresholdMs) : 0;

  return (
    <div data-testid="latency-chart">
      <div
        style={{
          display: 'flex',
          flexWrap: 'wrap',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 12,
          marginBottom: 8,
          fontSize: 12,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 14 }}>
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, color: 'var(--emerald-text)' }}>
            <span
              style={{
                width: 10,
                height: 2,
                background: 'var(--emerald-text)',
                display: 'inline-block',
              }}
            />
            Avg Latency
          </span>
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, color: 'var(--amber-text)' }}>
            <span
              style={{
                width: 10,
                height: 2,
                background: 'var(--amber-text)',
                display: 'inline-block',
              }}
            />
            P95 Latency
          </span>
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, color: 'var(--sky-text)' }}>
            <span
              style={{
                width: 8,
                height: 8,
                borderRadius: 2,
                background: 'rgba(56, 189, 248, 0.35)',
                display: 'inline-block',
              }}
            />
            Uptime %
          </span>
        </div>

        <div
          className="mono"
          data-testid="latency-chart-summary"
          style={{ color: 'var(--text-secondary)', fontSize: 11.5 }}
        >
          <span>{formatBucketLabel(activeBucket.bucket)}</span>
          {' · '}
          <span style={{ color: 'var(--emerald-text)' }}>
            avg {formatMs(activeBucket.avg_latency_ms)}
          </span>
          {' · '}
          <span style={{ color: 'var(--amber-text)' }}>
            p95 {formatMs(activeBucket.p95_latency_ms)}
          </span>
          {' · '}
          <span style={{ color: 'var(--sky-text)' }}>
            uptime {formatPct(activeBucket.uptime_pct)}
          </span>
          {' '}
          <span style={{ color: 'var(--text-muted)' }}>
            ({activeBucket.successful_checks}/{activeBucket.total_checks})
          </span>
        </div>
      </div>

      <svg
        viewBox={`0 0 ${width} ${height}`}
        width="100%"
        height={height}
        role="img"
        aria-label="Latency and uptime chart"
        style={{ display: 'block', overflow: 'visible' }}
      >
        <defs>
          <linearGradient id="rp-latency-area" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="#10b981" stopOpacity="0.28" />
            <stop offset="100%" stopColor="#10b981" stopOpacity="0.02" />
          </linearGradient>
        </defs>

        {gridTicks.map((t) => {
          const y = padTop + plotH * (1 - t);
          const label = `${Math.round(maxLatency * t)}ms`;
          return (
            <g key={t}>
              <line
                x1={padLeft}
                y1={y}
                x2={width - padRight}
                y2={y}
                stroke="var(--border-subtle)"
                strokeDasharray="3 3"
              />
              <text
                x={padLeft - 6}
                y={y + 3}
                textAnchor="end"
                fill="var(--text-muted)"
                fontSize="10"
                fontFamily="var(--font-mono)"
              >
                {label}
              </text>
            </g>
          );
        })}

        {showThresholdLine && (
          <g data-testid="latency-threshold-line">
            <line
              x1={padLeft}
              y1={thresholdY}
              x2={width - padRight}
              y2={thresholdY}
              stroke="#fb7185"
              strokeWidth={1.25}
              strokeDasharray="6 4"
            />
            <text
              x={width - padRight}
              y={Math.max(padTop + 10, thresholdY - 4)}
              textAnchor="end"
              fill="#fb7185"
              fontSize="10"
              fontFamily="var(--font-mono)"
            >
              {`Degraded: ${Math.round(degradedThresholdMs)}ms`}
            </text>
          </g>
        )}

        {/* Uptime % bars */}
        {series.map((bucket, idx) => {
          const pct = bucket.uptime_pct ?? 0;
          const barH = Math.max(2, (Math.min(100, Math.max(0, pct)) / 100) * (plotH * 0.35));
          const cx = xFor(idx);
          const fill =
            pct >= 99
              ? 'rgba(56, 189, 248, 0.22)'
              : pct >= 95
                ? 'rgba(251, 191, 36, 0.25)'
                : 'rgba(251, 113, 133, 0.3)';
          return (
            <rect
              key={`bar-${bucket.bucket}-${idx}`}
              x={cx - barWidth / 2}
              y={padTop + plotH - barH}
              width={barWidth}
              height={barH}
              rx={2}
              fill={fill}
            />
          );
        })}

        {areaPath && <path d={areaPath} fill="url(#rp-latency-area)" />}

        {p95Path && (
          <path
            d={p95Path}
            fill="none"
            stroke="#fbbf24"
            strokeWidth={1.75}
            strokeDasharray="4 3"
          />
        )}

        {avgPath && (
          <path d={avgPath} fill="none" stroke="#34d399" strokeWidth={2.25} />
        )}

        {/* Interactive points */}
        {series.map((bucket, idx) => {
          const cx = xFor(idx);
          const cy =
            bucket.avg_latency_ms !== null && Number.isFinite(bucket.avg_latency_ms)
              ? yForLatency(bucket.avg_latency_ms)
              : padTop + plotH;
          const isActive = idx === activeIdx;
          return (
            <g key={`pt-${bucket.bucket}-${idx}`}>
              <circle
                cx={cx}
                cy={cy}
                r={isActive ? 4.5 : 2.5}
                fill={isActive ? '#34d399' : '#10b981'}
                stroke="var(--bg-surface)"
                strokeWidth={1.5}
                tabIndex={0}
                onMouseEnter={() => setHoveredIdx(idx)}
                onFocus={() => setHoveredIdx(idx)}
                onMouseLeave={() => setHoveredIdx(null)}
                style={{ cursor: 'pointer', outline: 'none' }}
              >
                <title>
                  {`${formatBucketLabel(bucket.bucket)} | avg: ${formatMs(bucket.avg_latency_ms)} | p95: ${formatMs(bucket.p95_latency_ms)} | uptime: ${formatPct(bucket.uptime_pct)}`}
                </title>
              </circle>
            </g>
          );
        })}

        {/* X-axis start & end labels */}
        <text
          x={padLeft}
          y={height - 6}
          textAnchor="start"
          fill="var(--text-muted)"
          fontSize="10"
          fontFamily="var(--font-mono)"
        >
          {formatBucketLabel(series[0].bucket)}
        </text>
        {series.length > 1 && (
          <text
            x={width - padRight}
            y={height - 6}
            textAnchor="end"
            fill="var(--text-muted)"
            fontSize="10"
            fontFamily="var(--font-mono)"
          >
            {formatBucketLabel(series[series.length - 1].bucket)}
          </text>
        )}
      </svg>
    </div>
  );
}
