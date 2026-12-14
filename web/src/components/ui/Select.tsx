import { useAnchoredMenu } from './useAnchoredMenu';
import { AnimatePresence, motion } from 'framer-motion';
import { Check, ChevronDown, Search } from 'lucide-react';
import { useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { FormInput } from './FormField';

export interface SelectOption {
  value: string;
  label: string;
  desc?: string;
  icon?: ReactNode;
  filterGroup?: string;
}

interface SelectBaseProps {
  options: SelectOption[];
  ariaLabel?: string;
  placeholder?: string;
  disabled?: boolean;
  size?: 'xs' | 'sm' | 'md';
  prefix?: string;
  fitWidth?: boolean;
  searchable?: boolean;
  allowCustom?: boolean;
  searchPlaceholder?: string;
  menuMinWidth?: number;
  emptyText?: string;
  className?: string;
  filterGroups?: SelectOption[];
}

type SelectProps = SelectBaseProps & (
  | { multiple?: false; value: string; onChange: (value: string) => void }
  | { multiple: true; value: string[]; onChange: (value: string[]) => void }
);

export function Select(props: SelectProps) {
  const {
    options,
    ariaLabel,
    placeholder = '请选择',
    disabled = false,
    size = 'md',
    prefix,
    fitWidth = false,
    searchable = false,
    allowCustom = false,
    searchPlaceholder = '搜索选项...',
    menuMinWidth,
    emptyText = '没有匹配选项',
    className = '',
    filterGroups,
  } = props;
  const menuId = useId();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [filterGroup, setFilterGroup] = useState('');
  const [filterOpen, setFilterOpen] = useState(false);
  const filterTriggerRef = useRef<HTMLButtonElement>(null);

  const selected = props.multiple
    ? options.find((option) => option.value === props.value[0])
    : options.find((option) => option.value === props.value);
  const selectedCount = props.multiple ? props.value.length : 0;
  const selectedLabel = selected?.label ?? (props.multiple
    ? (selectedCount ? '选项不可用' : '')
    : props.value);
  const selectedGroup = filterGroups?.find((group) => group.value === filterGroup);
  const trimmedQuery = query.trim();
  const canUseCustom =
    !props.multiple && Boolean(searchable && allowCustom && trimmedQuery) &&
    !options.some((o) => o.value === trimmedQuery || o.label === trimmedQuery);

  const filteredOptions = useMemo(() => {
    const q = query.trim().toLowerCase();
    const scoped = filterGroup ? options.filter((option) => !option.filterGroup || option.filterGroup === filterGroup) : options;
    if (!searchable || !q) return scoped;
    return scoped.filter(
      (opt) =>
        opt.label.toLowerCase().includes(q) ||
        opt.value.toLowerCase().includes(q) ||
        (opt.desc && opt.desc.toLowerCase().includes(q)),
    );
  }, [options, query, searchable, filterGroup]);

  const visibleOptions = filterOpen ? filterGroups ?? [] : filteredOptions;

  const close = useCallback(() => setOpen(false), []);
  const estimatedHeight = Math.min(visibleOptions.length * 40 + (searchable ? 58 : 16) + (props.multiple ? 38 : 0), 320);
  const { triggerRef, menuRef, searchRef, pos } = useAnchoredMenu(open, close, estimatedHeight, menuMinWidth ?? (fitWidth ? 160 : 200), searchable);
  useEffect(() => {
    if (!open) {
      setQuery('');
      setFilterGroup('');
      setFilterOpen(false);
    }
  }, [open]);

  const heightCls =
    size === 'xs'
      ? 'h-8 px-2.5 text-[11px] rounded-xl gap-1.5'
      : size === 'sm'
        ? 'h-9 px-3 text-xs rounded-[10px] gap-2'
        : 'h-10 px-3.5 text-sm rounded-[10px] gap-2';

  function chooseCustom() {
    if (props.multiple) return;
    props.onChange(trimmedQuery);
    close();
  }

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        disabled={disabled}
        aria-label={ariaLabel ? [ariaLabel, selectedLabel, selectedCount > 1 ? `共 ${selectedCount} 项` : ''].filter(Boolean).join('，') : undefined}
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        onClick={() => !disabled && setOpen((v) => !v)}
        className={`flex ${fitWidth ? 'w-auto whitespace-nowrap' : 'w-full'} items-center justify-between border border-neutral-200/90 bg-[#F1F2F4] text-left text-neutral-900 transition hover:border-neutral-300 hover:bg-[#EAECEF] focus:border-emerald-500/60 focus:outline-none disabled:cursor-not-allowed disabled:opacity-50 dark:border-white/10 dark:bg-[#18181B] dark:text-neutral-100 dark:hover:border-white/20 dark:hover:bg-[#222226] ${heightCls} ${className}`}
      >
        <span className="flex min-w-0 items-center gap-1.5 font-medium">
          {prefix && (
            <span className="shrink-0 font-normal text-neutral-500 dark:text-neutral-400">
              {prefix}
            </span>
          )}
          {selected?.icon && <span aria-hidden="true" className="inline-flex shrink-0">{selected.icon}</span>}
          <span className="truncate">
            {selectedLabel || <span className="text-neutral-400">{placeholder}</span>}
          </span>
          {selectedCount > 1 && <span className="shrink-0 text-neutral-500 dark:text-neutral-400">+{selectedCount - 1}</span>}
        </span>
        <ChevronDown
          className={`h-3.5 w-3.5 shrink-0 text-neutral-400 transition-transform duration-150 ${
            open ? 'rotate-180 text-neutral-700 dark:text-neutral-200' : ''
          }`}
        />
      </button>

      {typeof document !== 'undefined' &&
        createPortal(
          <AnimatePresence>
            {open && (
              <motion.div
                id={menuId}
                ref={menuRef}
                onKeyDown={(event) => {
                  if (event.key === 'Escape' && filterOpen) {
                    event.stopPropagation();
                    setFilterOpen(false);
                    filterTriggerRef.current?.focus();
                  }
                }}
                initial={{ opacity: 0, y: -4, scale: 0.98 }}
                animate={{ opacity: 1, y: 0, scale: 1 }}
                exit={{ opacity: 0, y: -4, scale: 0.98 }}
                transition={{ duration: 0.14, ease: [0.16, 1, 0.3, 1] }}
                style={{
                  position: 'fixed',
                  top: pos.top,
                  left: pos.left,
                  width: pos.width,
                  maxHeight: Math.min(pos.maxHeight, 320),
                  zIndex: 100,
                }}
                className="flex flex-col overflow-hidden rounded-xl border border-neutral-200/90 bg-white/98 shadow-xl shadow-black/10 backdrop-blur-xl dark:border-white/10 dark:bg-[#16161A]/98 dark:shadow-black/60"
              >
                {searchable && (
                  <div className="flex shrink-0 items-center gap-2 border-b border-neutral-200/80 bg-white/98 p-2 dark:border-white/10 dark:bg-[#16161A]/98">
                    <div className="relative min-w-0 flex-1">
                      <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-neutral-400" />
                      <FormInput
                        ref={searchRef}
                        type="text"
                        value={query}
                        onChange={(e) => {
                          setQuery(e.target.value);
                          setFilterOpen(false);
                        }}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' && canUseCustom && !filterOpen) {
                            e.preventDefault();
                            chooseCustom();
                          }
                        }}
                        placeholder={searchPlaceholder}
                        className="h-8 w-full rounded-lg border border-neutral-200 bg-neutral-50 pl-8 pr-2.5 text-xs text-neutral-900 placeholder:text-neutral-400 focus:border-emerald-500/60 focus:outline-none dark:border-white/10 dark:bg-[#101015] dark:text-white"
                      />
                    </div>
                    {selectedGroup && (
                      <button
                        ref={filterTriggerRef}
                        type="button"
                        aria-label={`筛选国家或地区：${selectedGroup.label}`}
                        aria-expanded={filterOpen}
                        onClick={() => setFilterOpen((current) => !current)}
                        className="flex h-8 max-w-[48%] shrink-0 items-center gap-1.5 rounded-lg border border-neutral-200 bg-neutral-50 px-2 text-xs text-neutral-700 hover:bg-neutral-100 focus:border-emerald-500/60 focus:outline-none dark:border-white/10 dark:bg-[#101015] dark:text-neutral-200 dark:hover:bg-white/8"
                      >
                        {selectedGroup.icon && <span aria-hidden="true" className="inline-flex shrink-0">{selectedGroup.icon}</span>}
                        <span className="truncate">{selectedGroup.label}</span>
                        <ChevronDown className={`ml-auto h-3.5 w-3.5 shrink-0 text-neutral-400 transition-transform ${filterOpen ? 'rotate-180' : ''}`} />
                      </button>
                    )}
                  </div>
                )}
                <div key={filterOpen ? 'groups' : 'options'} className="min-h-0 flex-1 space-y-1 overflow-y-auto p-1.5">
                {!filterOpen && canUseCustom && (
                  <button
                    type="button"
                    onClick={chooseCustom}
                    className="flex w-full items-center justify-between gap-2 rounded-lg border border-dashed border-emerald-500/45 bg-emerald-500/8 px-3 py-2 text-left text-xs font-medium text-emerald-700 transition hover:bg-emerald-500/14 dark:text-emerald-300"
                  >
                    <span className="truncate font-mono">使用输入值：{trimmedQuery}</span>
                    <span className="shrink-0 text-[10px] opacity-80">Enter</span>
                  </button>
                )}
                {visibleOptions.length === 0 && !canUseCustom ? (
                  <div className="px-3 py-4 text-center text-xs text-neutral-400">
                    {emptyText}
                  </div>
                ) : visibleOptions.map((opt) => {
                  const active = filterOpen ? opt.value === filterGroup
                    : props.multiple ? props.value.includes(opt.value) : opt.value === props.value;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      aria-pressed={filterOpen || props.multiple ? active : undefined}
                      onClick={() => {
                        if (filterOpen) {
                          setFilterGroup(opt.value);
                          setFilterOpen(false);
                          filterTriggerRef.current?.focus();
                        } else if (props.multiple) {
                          props.onChange(active
                            ? props.value.filter((value) => value !== opt.value)
                            : [...props.value, opt.value]);
                        } else {
                          props.onChange(opt.value);
                          close();
                        }
                      }}
                      className={`flex w-full items-center justify-between gap-3 rounded-lg px-3 py-2 text-left text-xs transition ${
                        active
                          ? 'bg-emerald-500/10 font-semibold text-neutral-900 ring-1 ring-inset ring-emerald-500/25 dark:bg-white/12 dark:text-white dark:ring-white/10'
                          : 'text-neutral-700 hover:bg-neutral-100/90 dark:text-neutral-300 dark:hover:bg-white/6'
                      }`}
                    >
                      <div className="flex min-w-0 items-center gap-2.5">
                        {opt.icon && <span aria-hidden="true" className="shrink-0">{opt.icon}</span>}
                        <div className="min-w-0">
                          <div className="break-all font-medium leading-snug">{opt.label}</div>
                          {opt.desc && (
                            <div
                              className={`mt-0.5 truncate text-[11px] leading-snug ${
                                active
                                  ? 'text-neutral-600 dark:text-neutral-300'
                                  : 'text-neutral-500 dark:text-neutral-400'
                              }`}
                            >
                              {opt.desc}
                            </div>
                          )}
                        </div>
                      </div>
                      {active && (
                        <Check className="h-3.5 w-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
                      )}
                    </button>
                  );
                })}
                </div>
                {props.multiple && (
                  <div className="flex shrink-0 justify-end border-t border-neutral-200/80 px-2 py-1.5 dark:border-white/10">
                    <button type="button" onClick={() => { close(); triggerRef.current?.focus(); }} className="btn-secondary h-7 px-3 text-xs">
                      完成
                    </button>
                  </div>
                )}
              </motion.div>
            )}
          </AnimatePresence>,
          document.body,
        )}
    </>
  );
}
