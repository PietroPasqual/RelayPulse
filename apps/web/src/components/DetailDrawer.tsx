import { useEffect, type ReactNode } from 'react';
import { ArrowLeft, X } from 'lucide-react';

interface DetailDrawerProps {
  open: boolean;
  title: string;
  badge?: ReactNode;
  headerActions?: ReactNode;
  footer?: ReactNode;
  onClose: () => void;
  testId?: string;
  children: ReactNode;
}

/**
 * Responsive detail panel:
 * - Desktop (>= 861px): right slide-over drawer.
 * - Mobile (<= 860px): bottom sheet with Back button and body scroll lock.
 */
export function DetailDrawer({
  open,
  title,
  badge,
  headerActions,
  footer,
  onClose,
  testId,
  children,
}: DetailDrawerProps) {
  useEffect(() => {
    if (!open) return;

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown);

    const prevOverflow = document.body.style.overflow;
    if (window.innerWidth <= 860) {
      document.body.style.overflow = 'hidden';
    }

    return () => {
      window.removeEventListener('keydown', onKeyDown);
      document.body.style.overflow = prevOverflow;
    };
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div
      className="drawer-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={title}
      data-testid={testId}
      onClick={(e) => {
        if (e.target === e.currentTarget) {
          onClose();
        }
      }}
    >
      <div className="drawer-panel">
        <div className="drawer-header">
          <div className="drawer-title-group">
            <button
              type="button"
              className="btn btn-sm btn-icon drawer-back-btn"
              onClick={onClose}
              aria-label="Back"
            >
              <ArrowLeft size={16} />
            </button>
            <h2 className="drawer-title" title={title}>
              {title}
            </h2>
            {badge}
          </div>

          <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
            {headerActions}
            <button
              type="button"
              className="btn btn-sm btn-icon desktop-only"
              onClick={onClose}
              aria-label="Close detail panel"
            >
              <X size={15} />
            </button>
          </div>
        </div>

        <div className="drawer-body">{children}</div>

        {footer && <div className="drawer-footer">{footer}</div>}
      </div>
    </div>
  );
}
