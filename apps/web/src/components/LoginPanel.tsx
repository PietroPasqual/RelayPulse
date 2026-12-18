import { useEffect, useState, type FormEvent } from 'react';
import type { Session } from '@supabase/supabase-js';
import { supabase } from '../auth/supabase';

interface LoginPanelProps {
  onSessionChange: (session: Session | null) => void;
}

export function LoginPanel({ onSessionChange }: LoginPanelProps) {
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
      <div className="login-panel">
        <span>Entrou como {session.user.email}</span>
        <button type="button" onClick={() => void supabase?.auth.signOut()}>
          Sair
        </button>
      </div>
    );
  }

  return (
    <form className="login-panel" onSubmit={submit}>
      <input
        type="email"
        placeholder="E-mail"
        value={email}
        onChange={(e) => setEmail(e.target.value)}
        required
        autoComplete="email"
      />
      <input
        type="password"
        placeholder="Senha"
        value={password}
        onChange={(e) => setPassword(e.target.value)}
        required
        minLength={6}
        autoComplete={mode === 'signup' ? 'new-password' : 'current-password'}
      />
      <button type="submit" disabled={busy}>
        {mode === 'signup' ? 'Criar conta' : 'Entrar'}
      </button>
      <button
        type="button"
        onClick={() => setMode(mode === 'signup' ? 'signin' : 'signup')}
      >
        {mode === 'signup' ? 'Já tenho conta' : 'Criar conta'}
      </button>
      {message && <p role="status">{message}</p>}
    </form>
  );
}
