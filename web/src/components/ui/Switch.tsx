interface SwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label?: string;
  disabled?: boolean;
  size?: 'sm' | 'md';
}

export function Switch({
  checked,
  onChange,
  label,
  disabled = false,
  size = 'md',
}: SwitchProps) {
  const trackCls = size === 'sm' ? 'h-5 w-9' : 'h-6 w-11';
  const thumbCls = size === 'sm' ? 'h-4 w-4' : 'h-5 w-5';
  const translateOn = size === 'sm' ? 16 : 20;

  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={() => !disabled && onChange(!checked)}
      className="group inline-flex cursor-pointer items-center gap-2 rounded-full focus:outline-none focus-visible:ring-2 focus-visible:ring-emerald-500/40 disabled:cursor-not-allowed disabled:opacity-50"
    >
      <span
        className={`relative inline-flex shrink-0 rounded-full ring-1 ring-inset ring-black/8 transition-colors duration-200 dark:ring-white/10 ${trackCls} ${
          checked
            ? 'bg-emerald-500 group-hover:bg-emerald-400 dark:bg-emerald-500 dark:group-hover:bg-emerald-400'
            : 'bg-neutral-300 group-hover:bg-neutral-300/90 dark:bg-neutral-700 dark:group-hover:bg-neutral-600'
        }`}
      >
        <span
          style={{ transform: checked ? `translateX(${translateOn}px)` : 'translateX(0px)' }}
          className={`absolute top-0.5 left-0.5 rounded-full bg-white shadow-[0_1px_3px_rgba(0,0,0,0.28),0_1px_1px_rgba(0,0,0,0.12)] transition-transform duration-200 ease-[cubic-bezier(0.22,1,0.36,1)] ${thumbCls}`}
        />
      </span>
      {label && (
        <span className="text-xs font-medium text-neutral-700 dark:text-neutral-300">{label}</span>
      )}
    </button>
  );
}
