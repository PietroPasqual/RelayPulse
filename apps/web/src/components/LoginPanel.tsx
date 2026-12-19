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
        if (!data.session) setMessage('Conta criada. Confirme o e-mail e depois entre.');
      } else {
        const { error } = await supabase.auth.signInWithPassword({ email, password });
        if (error) throw error;
      }
    } catch (err) {
      setMessage(err instanceof Error ? err.message : 'Falha ao autenticar.');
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

  if (session) {
    return (
      <>
        <div className="connection-bar" aria-label="Sessão">
          <div className="connection-field">
            <span className="label">Conectado como</span>
            <span>{session.user.email}</span>
          </div>

          {orgs.length > 0 && onSelectOrg && (
            <div className="connection-field">
              <label htmlFor="session-org-select">Organização</label>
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
                + Nova org
              </button>
            )}
            <button type="button" className="btn" onClick={() => void supabase?.auth.signOut()}>
              Sair
            </button>
          </div>
        </div>

        {creatingOrg && onCreateOrg && (
          <form
            className="connection-bar"
            onSubmit={handleCreateOrgSubmit}
            aria-label="Criar organização"
          >
            <div className="connection-field">
              <label htmlFor="new-org-name">Nome da nova organização</label>
              <input
                id="new-org-name"
                className="input"
                type="text"
                value={newOrgName}
                onChange={(e) => setNewOrgName(e.target.value)}
                placeholder="Ex.: Minha Equipe"
                required
              />
            </div>
            <div className="connection-actions" style={{ display: 'flex', gap: 8, alignItems: 'flex-end' }}>
              <button type="submit" className="btn btn-primary" disabled={orgBusy || !newOrgName.trim()}>
                {orgBusy ? 'Criando…' : 'Criar'}
              </button>
              <button type="button" className="btn" onClick={() => setCreatingOrg(false)}>
                Cancelar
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
            <span>Erro ao carregar a organização: {orgError}</span>
            {onRetryOrgs && (
              <button
                type="button"
                className="btn btn-sm"
                onClick={onRetryOrgs}
                disabled={orgLoading}
              >
                {orgLoading ? 'Tentando…' : 'Tentar novamente'}
              </button>
            )}
          </div>
        )}
      </>
    );
  }

  return (
    <form className="connection-bar" onSubmit={submit} aria-label="Entrar na conta">
      <div className="connection-field">
        <label htmlFor="login-email">E-mail</label>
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
        <label htmlFor="login-password">Senha</label>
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
          {mode === 'signup' ? 'Criar conta' : 'Entrar'}
        </button>
        <button
          type="button"
          className="btn"
          onClick={() => setMode(mode === 'signup' ? 'signin' : 'signup')}
        >
          {mode === 'signup' ? 'Já tenho conta' : 'Criar conta'}
        </button>
      </div>
      {message && <p role="status" className="login-message">{message}</p>}
    </form>
  );
}
