import { AnimatePresence, motion } from 'framer-motion';
import { ChevronDown, Search } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import type { UserGroupOption } from '../lib/types';
import { getPlatformSpec, PlatformIcon } from './PlatformIcon';
import { FormInput } from './ui/FormField';

interface GroupPickerProps {
  value: string;
  onChange: (slug: string) => void;
  groups: UserGroupOption[];
  placeholder?: string;
  disabled?: boolean;
}

export function GroupPicker({
  value,
  onChange,
  groups,
  placeholder = '请选择路由分组',
  disabled = false,
}: GroupPickerProps) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const [pos, setPos] = useState<{ top: number; left: number; width: number }>({
    top: -9999,
    left: -9999,
    width: 360,
  });

  const sortedGroups = useMemo(
    () =>
      [...groups].sort(
        (a, b) => (a.sort_order ?? 999) - (b.sort_order ?? 999) || a.name.localeCompare(b.name),
      ),
    [groups],
  );

  const selected = sortedGroups.find((g) => g.slug === value || g.id === value);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return sortedGroups;
    return sortedGroups.filter(
      (g) =>
        g.name.toLowerCase().includes(q) ||
        g.slug.toLowerCase().includes(q) ||
        (g.description && g.description.toLowerCase().includes(q)),
    );
  }, [query, sortedGroups]);

  const updatePos = useCallback(() => {
    const tr = triggerRef.current;
    if (!tr) return;
    const rect = tr.getBoundingClientRect();
    const estHeight = Math.min(filtered.length * 88 + 62, 360);
    const spaceBelow = window.innerHeight - rect.bottom;
    const openUp = spaceBelow < estHeight && rect.top > estHeight;
    const top = openUp ? Math.max(8, rect.top - estHeight - 6) : rect.bottom + 6;
    const width = Math.min(Math.max(rect.width, 320), window.innerWidth - 16);
    const left = Math.max(8, Math.min(rect.left, window.innerWidth - width - 8));
    setPos({ top, left, width });
  }, [filtered.length]);

  useLayoutEffect(() => {
    if (!open) return;
    updatePos();
    const onScrollOrResize = () => updatePos();
    window.addEventListener('scroll', onScrollOrResize, true);
    window.addEventListener('resize', onScrollOrResize);
    return () => {
      window.removeEventListener('scroll', onScrollOrResize, true);
      window.removeEventListener('resize', onScrollOrResize);
    };
  }, [open, updatePos]);

  useEffect(() => {
    if (!open) {
      setQuery('');
      return;
    }
    const timer = window.setTimeout(() => searchRef.current?.focus(), 30);
    const onDown = (e: MouseEvent) => {
      const t = e.target as Node;
      if (triggerRef.current?.contains(t) || menuRef.current?.contains(t)) return;
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  const formatRate = (bps?: number) => {
    const val = (bps ?? 10000) / 10000;
    return `${val % 1 === 0 ? val.toFixed(0) : Number(val.toFixed(2))}x`;
  };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        disabled={disabled}
        onClick={() => !disabled && setOpen((v) => !v)}
        className={`flex h-11 w-full items-center justify-between gap-2 rounded-xl border bg-white px-3 text-left transition focus:outline-none disabled:cursor-not-allowed disabled:opacity-50 dark:bg-[#13141A] ${
          open
            ? 'border-emerald-500/70 ring-2 ring-emerald-500/20'
            : 'border-neutral-200 hover:border-neutral-300 dark:border-white/12 dark:hover:border-white/25'
        }`}
      >
        {selected ? (
          <div className="flex min-w-0 items-center gap-2">
            <span
              className={`inline-flex min-w-0 items-center gap-1.5 rounded-lg px-2.5 py-1 text-xs font-medium [&>svg]:shrink-0 ${getPlatformSpec(selected.category).badgeCls}`}
            >
              <PlatformIcon platform={selected.category} size={14} />
              <span className="truncate">{selected.name}</span>
              {(selected.effective_multiplier_bps ?? selected.rate_multiplier_bps) !==
              selected.rate_multiplier_bps ? (
                <span className="inline-flex shrink-0 items-center gap-1 rounded bg-black/10 px-1.5 py-0.5 font-mono text-[10px] dark:bg-white/12">
                  <span className="line-through opacity-55">
                    {formatRate(selected.rate_multiplier_bps)}
                  </span>
                  <span className="font-semibold text-emerald-600 dark:text-emerald-300">
                    {formatRate(selected.effective_multiplier_bps)}
                  </span>
                </span>
              ) : (
                <span className="shrink-0 rounded bg-black/10 px-1.5 py-0.5 font-mono text-[10px] dark:bg-white/12">
                  {formatRate(selected.rate_multiplier_bps)}
                </span>
              )}
            </span>
            {selected.account_count !== undefined && (
              <span
                className={`hidden items-center gap-1 text-[11px] sm:inline-flex ${
                  (selected.healthy_account_count ?? 0) > 0
                    ? 'text-emerald-600 dark:text-emerald-400'
                    : 'text-neutral-400'
                }`}
              >
                <span
                  className={`h-1.5 w-1.5 rounded-full ${
                    (selected.healthy_account_count ?? 0) > 0
                      ? 'bg-emerald-500'
                      : 'bg-neutral-400'
                  }`}
                />
                {(selected.healthy_account_count ?? 0) > 0
                  ? '在线'
                  : (selected.account_count ?? 0) > 0
                    ? '离线'
                    : '待接入'}
              </span>
            )}
          </div>
        ) : (
          <span className="text-xs text-neutral-400">{placeholder}</span>
        )}
        <ChevronDown
          className={`h-4 w-4 shrink-0 text-neutral-400 transition-transform duration-150 ${
            open ? 'rotate-180 text-emerald-500' : ''
          }`}
        />
      </button>

      {typeof document !== 'undefined' &&
        createPortal(
          <AnimatePresence>
            {open && (
              <motion.div
                ref={menuRef}
                initial={{ opacity: 0, y: -6, scale: 0.985 }}
                animate={{ opacity: 1, y: 0, scale: 1 }}
                exit={{ opacity: 0, y: -6, scale: 0.985 }}
                transition={{ duration: 0.14, ease: [0.16, 1, 0.3, 1] }}
                style={{
                  position: 'fixed',
                  top: pos.top,
                  left: pos.left,
                  width: pos.width,
                  zIndex: 110,
                }}
                className="overflow-hidden rounded-2xl border border-neutral-200 bg-white/98 shadow-2xl shadow-black/15 backdrop-blur-xl dark:border-white/12 dark:bg-[#14161D]/98 dark:shadow-black/70"
              >
                <div className="border-b border-neutral-200/80 p-2.5 dark:border-white/10">
                  <div className="relative">
                    <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
                    <FormInput
                      ref={searchRef}
                      type="text"
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                      placeholder="搜索分组..."
                      className="h-9 w-full rounded-lg border border-neutral-200 bg-neutral-50 pl-9 pr-3 text-xs text-neutral-900 placeholder:text-neutral-400 focus:border-emerald-500/60 focus:outline-none dark:border-white/10 dark:bg-[#0E1015] dark:text-white"
                    />
                  </div>
                </div>

                <div className="max-h-72 space-y-1 overflow-y-auto p-1.5">
                  {filtered.length === 0 ? (
                    <div className="px-4 py-6 text-center text-xs text-neutral-400">
                      未找到匹配的分组
                    </div>
                  ) : (
                    filtered.map((g) => {
                      const active = g.slug === value || g.id === value;
                      const spec = getPlatformSpec(g.category);
                      const effBps = g.effective_multiplier_bps ?? g.rate_multiplier_bps;
                      const healthy = g.healthy_account_count ?? 0;
                      const totalAcc = g.account_count ?? 0;
                      return (
                        <button
                          key={g.id}
                          type="button"
                          onClick={() => {
                            onChange(g.slug);
                            setOpen(false);
                          }}
                          className={`w-full rounded-xl px-3 py-2.5 text-left transition ${
                            active
                              ? 'bg-emerald-500/12 ring-1 ring-emerald-500/40 dark:bg-[#1D2430]'
                              : 'hover:bg-neutral-100/90 dark:hover:bg-white/6'
                          }`}
                        >
                          <div className="flex items-center justify-between gap-2">
                            <span
                              className={`inline-flex min-w-0 items-center gap-1.5 rounded-lg px-2 py-0.5 text-xs font-semibold [&>svg]:shrink-0 ${spec.badgeCls}`}
                            >
                              <PlatformIcon platform={g.category} size={13} />
                              <span className="wrap-anywhere">{g.name}</span>
                            </span>
                            <span
                              className={`shrink-0 inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 font-mono text-[11px] font-semibold ${
                                active
                                  ? 'bg-emerald-500/20 text-emerald-700 dark:text-emerald-300'
                                  : 'bg-neutral-100 text-neutral-600 dark:bg-white/8 dark:text-neutral-300'
                              }`}
                            >
                              {effBps !== g.rate_multiplier_bps ? (
                                <>
                                  <span className="line-through opacity-55">
                                    {formatRate(g.rate_multiplier_bps)}
                                  </span>
                                  <span className="text-emerald-600 dark:text-emerald-300">
                                    {formatRate(effBps)}
                                  </span>
                                </>
                              ) : (
                                <span>{effBps === 0 ? '免费' : `${formatRate(effBps)} 倍率`}</span>
                              )}
                            </span>
                          </div>

                          {g.description && (
                            <p className="mt-1.5 line-clamp-2 text-[11px] leading-relaxed text-neutral-500 dark:text-neutral-400">
                              {g.description}
                            </p>
                          )}

                          <div className="mt-2 flex flex-wrap items-center gap-2 text-[10px]">
                            <span
                              className={`inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 font-medium ${
                                healthy > 0
                                  ? 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-400'
                                  : 'bg-neutral-500/10 text-neutral-500 dark:text-neutral-400'
                              }`}
                            >
                              <span
                                className={`h-1.5 w-1.5 rounded-full ${
                                  healthy > 0 ? 'bg-emerald-500' : 'bg-neutral-400'
                                }`}
                              />
                              {totalAcc > 0 ? (healthy > 0 ? '在线' : '离线') : '待接入'}
                            </span>
                            {g.cache_hit_rate_24h !== null && g.cache_hit_rate_24h !== undefined && (
                              <span className="rounded-md bg-sky-500/10 px-1.5 py-0.5 font-mono text-sky-600 dark:text-sky-300">
                                缓存 {g.cache_hit_rate_24h.toFixed(1)}%
                              </span>
                            )}
                            {g.success_rate_24h !== null && g.success_rate_24h !== undefined && (
                              <span className="rounded-md bg-violet-500/10 px-1.5 py-0.5 font-mono text-violet-600 dark:text-violet-300">
                                成功率 {g.success_rate_24h.toFixed(1)}%
                              </span>
                            )}
                            {g.visibility === 'exclusive' && (
                              <span className="rounded-md bg-amber-500/10 px-1.5 py-0.5 text-amber-600 dark:text-amber-300">
                                专属分组
                              </span>
                            )}
                          </div>
                        </button>
                      );
                    })
                  )}
                </div>
              </motion.div>
            )}
          </AnimatePresence>,
          document.body,
        )}
    </>
  );
}
