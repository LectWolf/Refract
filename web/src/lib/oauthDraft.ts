import { useEffect, useRef, useState } from 'react';
import { normalizeErrorMessage, type OAuthTokenExchangeResult } from './api';

export function useOAuthDraft(onError: (message: string) => void) {
  const generation = useRef(0);
  const [oauthSessionId, setOauthSessionId] = useState('');
  const [oauthAuthUrl, setOauthAuthUrl] = useState('');
  const [oauthCallbackInput, setOauthCallbackInput] = useState('');

  useEffect(() => () => { generation.current += 1; }, []);

  function invalidateOAuthLink() {
    generation.current += 1;
    setOauthSessionId('');
    setOauthAuthUrl('');
    setOauthCallbackInput('');
  }

  function applyOAuthLink(link: { session_id: string; auth_url: string }) {
    setOauthSessionId(link.session_id);
    setOauthAuthUrl(link.auth_url);
  }

  async function runOAuthRequest<T>(
    setBusy: (busy: boolean) => void,
    request: () => Promise<T>,
    apply: (result: T, isCurrent: () => boolean) => void | Promise<void>,
  ) {
    const version = generation.current;
    const isCurrent = () => generation.current === version;
    setBusy(true);
    try {
      const result = await request();
      if (isCurrent()) await apply(result, isCurrent);
    } catch (error) {
      if (isCurrent()) onError(normalizeErrorMessage((error as Error).message));
    } finally {
      if (isCurrent()) setBusy(false);
    }
  }

  return { oauthSessionId, oauthAuthUrl, oauthCallbackInput, setOauthCallbackInput, invalidateOAuthLink, applyOAuthLink, runOAuthRequest };
}

export function oauthTokenFields(token: OAuthTokenExchangeResult) {
  return {
    access: token.access_token,
    refresh: token.refresh_token,
    expiresAt: token.expires_at_epoch_secs,
    accountId: token.account_id || '',
    tokenUrl: token.token_url,
    clientId: token.client_id,
    email: token.email || '',
    planType: token.plan_type || '',
    subscriptionExpiresAt: token.subscription_expires_at ?? null,
    projectId: token.project_id || '',
  };
}
