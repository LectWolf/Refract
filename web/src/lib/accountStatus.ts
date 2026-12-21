import { useEffect, useState } from 'react';
import type { AccountWithHealth } from './types';

export function accountFailureLabel(reason?: string | null) {
  if (reason?.includes('HTTP 402')) return '上游计费异常';
  if (reason?.includes('HTTP 400')) return '上游账号异常';
  if (reason?.includes('HTTP 403')) return '上游拒绝访问';
  return '凭据失效';
}

function oauthExpiryMs(row: AccountWithHealth) {
  const seconds = row.oauth_expires_at;
  return seconds != null && Number.isFinite(seconds) && seconds > 0 ? seconds * 1000 : null;
}

export function oauthAccountIssue(row: AccountWithHealth, now: number) {
  const expiry = oauthExpiryMs(row);
  if (expiry == null && row.oauth_has_refresh_token == null
    && !row.account.credential_kind?.startsWith('oauth') && row.account.account_type !== 'oauth') return null;

  const expiredAt = expiry != null && expiry <= now
    ? `访问令牌已于 ${new Date(expiry).toLocaleString('zh-CN', { hour12: false })} 到期`
    : null;
  const reason = row.account.auth_error
    || (row.health?.status === 'auth_expired' ? row.health.reason : undefined);
  if (reason?.includes('重新授权')) {
    return { label: '需要重新授权', reason: expiredAt ? `${expiredAt} · ${reason}` : reason, requiresReauthorization: true };
  }
  if (!expiredAt) return null;

  const requiresReauthorization = row.oauth_has_refresh_token === false;
  return {
    label: 'OAuth 已过期',
    reason: [
      expiredAt,
      requiresReauthorization ? '缺少刷新令牌，请重新授权' : reason,
    ].filter(Boolean).join(' · '),
    requiresReauthorization,
  };
}

export function accountBlockTimes(row: AccountWithHealth) {
  const { account, health } = row;
  return [
    row.temp_unschedulable_until ?? account.temp_unschedulable_until,
    row.rate_limit_reset_at ?? account.rate_limit_reset_at,
    row.overload_until ?? account.overload_until,
    health?.until,
    ...Object.values(account.model_rate_limits ?? {}),
  ];
}

export function useAccountStatusClock(accounts: AccountWithHealth[]) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const nextExpiry = accounts.flatMap((row) => [
      ...accountBlockTimes(row).map((value) => value ? Date.parse(value) : 0),
      oauthExpiryMs(row) ?? 0,
    ])
      .filter((until) => until > now)
      .reduce((first, until) => Math.min(first, until), Infinity);
    if (!Number.isFinite(nextExpiry)) return;
    const delay = Math.min(2147483647, Math.max(0, nextExpiry - Date.now() + 10));
    const timer = window.setTimeout(() => setNow(Date.now()), delay);
    return () => window.clearTimeout(timer);
  }, [accounts, now]);
  return Math.max(now, Date.now());
}
