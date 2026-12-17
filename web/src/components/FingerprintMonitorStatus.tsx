import type { FingerprintMonitor } from '../lib/types';
import { Tooltip } from './ui/Tooltip';

export function FingerprintMonitorStatus({ monitor }: { monitor?: FingerprintMonitor | null }) {
  if (!monitor) return null;
  const { last, paused_model: paused, next_at: next } = monitor;
  const time = (date: string) => new Date(date).toLocaleString('zh-CN', { timeZone: 'Asia/Shanghai', hour12: false });
  const label = paused ? '指纹异常 · 模型暂停' : !last ? '等待指纹检测' :
    last.verdict === 'match' ? '指纹通过' : '指纹待复核';
  return (
    <Tooltip content={<div className="space-y-1">
      <div>模型 {paused || monitor.settings.model}</div>
      {last && <div>上次 {time(last.tested_at)} · {last.reason}</div>}
      <div>下次检测 {time(next)}</div>
    </div>} className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${paused ? 'bg-rose-500/12 text-rose-600 dark:text-rose-300' :
      'bg-sky-500/10 text-sky-700 dark:text-sky-300'}`}>
      {label}
    </Tooltip>
  );
}
