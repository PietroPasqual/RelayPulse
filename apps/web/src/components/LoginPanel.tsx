import { useEffect, useState, type FormEvent } from 'react';
import type { Session } from '@supabase/supabase-js';
import type { OrgSummary } from '../api/types';
import { supabase } from '../auth/supabase';

interface LoginPanelProps {
  onSessionChange: (session: Session | null) => void;
  orgError?: string | null;
  orgs?: OrgSummary[];
  selectedOrgId?: string;
  onSelectOrg?: (orgId: string) => void;
  onCreateOrg?: (name: string) => Promise<void>;
  onRetryOrgs?: () => void;
  orgLoading?: boolean;
}

export function LoginPanel({
  onSessionChange,
  orgError,
  orgs = [],
  selectedOrgId = '',
  onSelectOrg,
  onCreateOrg,
  onRetryOrgs,
  orgLoading = false,
}: LoginPanelProps) {
  const [session, setSession] = useState<Session | null>(null);
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [mode, setMode] = useState<'signin' | 'signup'>('signin');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [creatingOrg, setCreatingOrg] = useState(false);
  const [newOrgName, setNewOrgName] = useState('');
  const [orgBusy, setOrgBusy] = useState(false);
  const [copiedUserId, setCopiedUserId] = useState(false);

  useEffect(() => {
    if (!supabase) return;
    let active = true;
    supabase.auth.getSession().then(({ data }) => {
      if (!active) return;
      setSession(data.session);
      onSessionChange(data.session);
    });
    const { data: sub } = supabase.auth.onAuthStateChange((_event, next) => {
      setSession(next);
      onSessionChange(next);
    });
    return () => {
      active = false;
      sub.subscription.unsubscribe();
    };
  }, [onSessionChange]);

  if (!supabase) return null;

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!supabase) return;
    setBusy(true);
    setMessage(null);
    try {
      if (mode === 'signup') {
        const { data, error } = await supabase.auth.signUp({ email, password });
        if (error) throw error;
        if (!data.session) setMessage('Account created. Confirm your email before signing in.');
      } else {
        const { error } = await supabase.auth.signInWithPassword({ email, password });
        if (error) throw error;
      }
    } catch (err) {
      setMessage(err instanceof Error ? err.message : 'Authentication failed.');
    } finally {
      setBusy(false);
    }
  }

  async function handleCreateOrgSubmit(event: FormEvent) {
    event.preventDefault();
    if (!onCreateOrg || !newOrgName.trim()) return;
    setOrgBusy(true);
    try {
      await onCreateOrg(newOrgName.trim());
      setNewOrgName('');
      setCreatingOrg(false);
    } finally {
      setOrgBusy(false);
    }
  }

  async function handleCopyUserId() {
    if (!session?.user.id) return;
    try {
      await navigator.clipboard?.writeText(session.user.id);
      setCopiedUserId(true);
      window.setTimeout(() => setCopiedUserId(false), 2000);
    } catch {
      // Clipboard may be unavailable in non-HTTPS/test environments
    }
  }

  if (session) {
    return (
      <>
        <div className="connection-bar" aria-label="Session">
          <div className="connection-field">
            <span className="label">Signed in as</span>
            <span>{session.user.email}</span>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginTop: 2 }}>
              <code
                className="mono"
                style={{ fontSize: 11, color: 'var(--text-muted)' }}
                title={session.user.id}
              >
                {session.user.id}
              </code>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void handleCopyUserId()}
                style={{ padding: '1px 6px', fontSize: 11 }}
              >
                {copiedUserId ? 'Copied!' : 'Copy User ID'}
              </button>
            </div>
          </div>

          {orgs.length > 0 && onSelectOrg && (
            <div className="connection-field">
              <label htmlFor="session-org-select">Organization</label>
              <select
                id="session-org-select"
                className="select"
                value={selectedOrgId}
                disabled={orgLoading}
                onChange={(e) => onSelectOrg(e.target.value)}
              >
                {orgs.map((org) => (
                  <option key={org.id} value={org.id}>
                    {org.name} ({org.slug})
                  </option>
                ))}
              </select>
            </div>
          )}

          <div className="connection-actions" style={{ display: 'flex', gap: 8, alignItems: 'flex-end' }}>
            {onCreateOrg && !creatingOrg && (
              <button
                type="button"
                className="btn"
                onClick={() => setCreatingOrg(true)}
                disabled={orgLoading}
              >
                + New org
              </button>
            )}
            <button type="button" className="btn" onClick={() => void supabase?.auth.signOut()}>
              Sign out
            </button>
          </div>
        </div>

        {creatingOrg && onCreateOrg && (
          <form
            className="connection-bar"
            onSubmit={handleCreateOrgSubmit}
            aria-label="Create organization"
          >
            <div className="connection-field">
              <label htmlFor="new-org-name">New organization name</label>
              <input
                id="new-org-name"
                className="input"
                type="text"
                value={newOrgName}
                onChange={(e) => setNewOrgName(e.target.value)}
                placeholder="e.g. My Team"
                required
              />
            </div>
            <div className="connection-actions" style={{ display: 'flex', gap: 8, alignItems: 'flex-end' }}>
              <button type="submit" className="btn btn-primary" disabled={orgBusy || !newOrgName.trim()}>
                {orgBusy ? 'Creating…' : 'Create'}
              </button>
              <button type="button" className="btn" onClick={() => setCreatingOrg(false)}>
                Cancel
              </button>
            </div>
          </form>
        )}

        {orgError && (
          <div
            role="alert"
            className="alert-error"
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              gap: 12,
              flexWrap: 'wrap',
              marginBottom: 12,
            }}
          >
            <span>Failed to load organization: {orgError}</span>
            {onRetryOrgs && (
              <button
                type="button"
                className="btn btn-sm"
                onClick={onRetryOrgs}
                disabled={orgLoading}
              >
                {orgLoading ? 'Retrying…' : 'Retry'}
              </button>
            )}
          </div>
        )}
      </>
    );
  }

  return (
    <form className="connection-bar" onSubmit={submit} aria-label="Sign in">
      <div className="connection-field">
        <label htmlFor="login-email">Email</label>
        <input
          id="login-email"
          className="input"
          type="email"
          value={email}
          onChange={(e) => setEmail(e.target.value)}
          required
          autoComplete="email"
        />
      </div>
      <div className="connection-field">
        <label htmlFor="login-password">Password</label>
        <input
          id="login-password"
          className="input"
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          required
          minLength={6}
          autoComplete={mode === 'signup' ? 'new-password' : 'current-password'}
        />
      </div>
      <div className="connection-actions">
        <button type="submit" className="btn btn-primary" disabled={busy}>
          {mode === 'signup' ? 'Create account' : 'Sign in'}
        </button>
        <button
          type="button"
          className="btn"
          onClick={() => setMode(mode === 'signup' ? 'signin' : 'signup')}
        >
          {mode === 'signup' ? 'I already have an account' : 'Create account'}
        </button>
      </div>
      {message && <p role="status" className="login-message">{message}</p>}
    </form>
  );
}
