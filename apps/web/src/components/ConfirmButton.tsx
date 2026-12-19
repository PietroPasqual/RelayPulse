import { useEffect, useState, type ReactNode } from 'react';

interface ConfirmButtonProps {
  onConfirm: () => void;
  disabled?: boolean;
  className?: string;
  confirmLabel?: string;
  ariaLabel?: string;
  timeoutMs?: number;
  children: ReactNode;
}

/**
 * Two-click inline confirmation button for destructive actions.
 * First click arms the button; second click within `timeoutMs` fires `onConfirm`.
 */
export function ConfirmButton({
  onConfirm,
  disabled = false,
  className = 'btn btn-sm btn-danger',
  confirmLabel = 'Confirm?',
  ariaLabel,
  timeoutMs = 4000,
  children,
}: ConfirmButtonProps) {
  const [armed, setArmed] = useState(false);

  useEffect(() => {
    if (!armed) return;
    const id = window.setTimeout(() => setArmed(false), timeoutMs);
    return () => window.clearTimeout(id);
  }, [armed, timeoutMs]);

  function handleClick() {
    if (disabled) return;
    if (armed) {
      setArmed(false);
      onConfirm();
    } else {
      setArmed(true);
    }
  }

  return (
    <button
      type="button"
      className={className}
      disabled={disabled}
      onClick={handleClick}
      aria-label={armed && ariaLabel ? `Confirm ${ariaLabel}` : ariaLabel}
      data-armed={armed ? 'true' : undefined}
    >
      {armed ? confirmLabel : children}
    </button>
  );
}
