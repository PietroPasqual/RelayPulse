import { useEffect, useState, type FormEvent } from 'react';
import type { Session } from '@supabase/supabase-js';
import { supabase } from '../auth/supabase';

interface LoginPanelProps {
  onSessionChange: (session: Session | null) => void;
  orgError?: string | null;
}

export function LoginPanel({ onSessionChange, orgError }: LoginPanelProps) {
  const [session, setSession] = useState<Session | null>(null);
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [mode, setMode] = useState<'signin' | 'signup'>('signin');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);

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

  if (session) {
    return (
      <>
      <div className="connection-bar" aria-label="Sessão">
        <div className="connection-field">
          <span className="label">Conectado como</span>
          <span>{session.user.email}</span>
        </div>
        <div className="connection-actions">
          <button type="button" className="btn" onClick={() => void supabase?.auth.signOut()}>
            Sair
          </button>
        </div>
      </div>
        {orgError && (
          <p role="alert" className="login-message">
            Erro ao carregar a organização: {orgError}
          </p>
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
