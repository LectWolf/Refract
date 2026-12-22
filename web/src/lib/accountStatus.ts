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
    account.oauth_quota?.window_5h_reset_at,
    account.oauth_quota?.window_7d_reset_at,
    ...(row.exhausted_provider_windows ?? []),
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

type Block = {
  reason: string;
  until?: string | null;
  action: 'clear' | 'usage' | 'balance' | 'auth' | 'enable' | 'wait' | 'credential';
  model?: string;
  probe?: boolean;
};

function blockTime(value: string) {
  return new Date(value).toLocaleString('zh-CN', {
    month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false,
  });
}

export function schedulingStatus(row: AccountWithHealth, now: number) {
  const { account, health } = row;
  const disabled = account.enabled === false || health.status === 'disabled';
  const oauth = disabled ? null : oauthAccountIssue(row, now);
  const blocks: Block[] = [];
  const active = (time?: string | null, flag = false) => time ? Date.parse(time) > now : flag;
  const [temporary, limit, overload, cooldown] = accountBlockTimes(row);
  const authError = account.auth_error || (health.status === 'auth_expired' ? health.reason : null);
  if (disabled) {
    blocks.push({ reason: '已手动停用', action: 'enable' });
  } else if (oauth) {
    blocks.push({ reason: oauth.reason || oauth.label, action: 'auth' });
  } else if (authError || health.status === 'auth_expired') {
    blocks.push({ reason: authError || accountFailureLabel(authError), action: 'credential' });
  }
  if (active(temporary, row.effective_temp_unschedulable)) {
    const raw = row.temp_unschedulable_reason || account.temp_unschedulable_reason || '命中临时停调规则';
    const reason = raw.replace(/^upstream_balance_low/, '上游余额不足')
      .replace(/^Upstream 401 temporary cooldown/, '上游认证失败，暂时冷却');
    blocks.push({ reason, until: temporary, action: 'clear' });
  }
  if (active(overload, row.effective_overloaded)) {
    blocks.push({ reason: '上游过载冷却中', until: overload, action: 'clear' });
  }
  if (active(limit, row.effective_rate_limited)) {
    blocks.push({ reason: '限流冷却', until: limit, action: 'clear' });
  }
  if (health.status === 'cooldown' && active(cooldown, true)) {
    blocks.push({ reason: health.reason || '冷却中', until: cooldown, action: 'clear' });
  }
  if (health.status === 'probing_failback') {
    blocks.push({ reason: health.reason || '等待恢复探测', until: health.next_probe_at, probe: true, action: 'clear' });
  }
  const quota = account.oauth_quota;
  for (const window of ['5h', '7d'] as const) {
    if (!quota || (window === '5h' && quota.window_5h_absent)) continue;
    const used = quota[`window_${window}_used_pct`];
    const until = quota[`window_${window}_reset_at`];
    const threshold = account[`auto_pause_${window}_threshold`] ?? 100;
    if (threshold > 0 && used != null && used >= threshold && active(until, true)) {
      blocks.push({ reason: `${window} 已用 ${used}%，暂停阈值 ${threshold}%`, until, action: 'usage' });
    }
  }
  for (const until of row.exhausted_provider_windows ?? []) {
    if (active(until, true)) blocks.push({ reason: '上游额度已用尽', until, action: 'balance' });
  }
  const full = Boolean(account.concurrency_limit && (row.active_concurrency ?? 0) >= account.concurrency_limit);
  if (full) blocks.push({ reason: '并发已满，等待请求结束', action: 'wait' });
  for (const [model, until] of Object.entries(account.model_rate_limits ?? {})) {
    if (active(until)) blocks.push({ reason: '模型限流', model, until, action: 'clear' });
  }
  const monitor = account.fingerprint_monitor;
  if (monitor?.paused_model) {
    blocks.push({ reason: '指纹检测暂停', model: monitor.paused_model, until: monitor.next_at, probe: true, action: 'clear' });
  }
  const limited = blocks.some((b) => b.model);
  const blocked = blocks.some((b) => !b.model);
  const hard = disabled || Boolean(authError || oauth || health.status === 'auth_expired');
  const temporaryBlock = blocked && !hard;
  const label = disabled ? '已停用' : oauth?.label ?? (hard ? '不可调度'
    : blocked ? '临时不可调度' : limited ? '部分模型暂停' : '在线');
  const reasons = blocks.map((b) => {
    const reason = b.model ? b.model + ' · ' + b.reason : b.reason;
    if (!b.until) return reason;
    return reason + (b.probe ? ' · 下次探测 ' : ' · 预计恢复 ') + blockTime(b.until);
  });
  return { disabled, blocked, limited, hard, temporaryBlock, label, reasons, oauth,
    canClear: !disabled && blocks.some((b) => b.action === 'clear' || b.action === 'credential'),
    queryUsage: !disabled && blocks.some((b) => b.action === 'usage'),
    queryBalance: !disabled && blocks.some((b) => b.action === 'balance'),
  };
}
