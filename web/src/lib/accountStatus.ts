import { useEffect, useState } from 'react';
import type { AccountWithHealth } from './types';

export function accountFailureLabel(reason?: string | null) {
  if (reason?.includes('HTTP 402')) return '上游计费异常';
  if (reason?.includes('HTTP 400')) return '上游账号异常';
  if (reason?.includes('HTTP 403')) return '上游拒绝访问';
  return '凭据失效';
}

export function accountBlockTimes(row: AccountWithHealth) {
  const { account, health } = row;
  return [
    row.temp_unschedulable_until ?? account.temp_unschedulable_until,
    row.rate_limit_reset_at ?? account.rate_limit_reset_at,
    row.overload_until ?? account.overload_until,
    health.until,
    ...Object.values(account.model_rate_limits ?? {}),
  ];
}

export function useAccountStatusClock(accounts: AccountWithHealth[]) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const nextExpiry = accounts.flatMap(accountBlockTimes)
      .map((value) => value ? Date.parse(value) : 0)
      .filter((until) => until > now)
      .reduce((first, until) => Math.min(first, until), Infinity);
    if (!Number.isFinite(nextExpiry)) return;
    const delay = Math.min(2147483647, Math.max(0, nextExpiry - Date.now() + 10));
    const timer = window.setTimeout(() => setNow(Date.now()), delay);
    return () => window.clearTimeout(timer);
  }, [accounts, now]);
  return now;
}
