import { Check, Minus } from 'lucide-react';

interface CheckboxProps {
  checked: boolean;
  indeterminate?: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  label?: string;
  ariaLabel?: string;
  className?: string;
}

export function Checkbox({
  checked,
  indeterminate = false,
  onChange,
  disabled = false,
  label,
  ariaLabel,
  className = '',
}: CheckboxProps) {
  const active = checked || indeterminate;

  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={indeterminate ? 'mixed' : checked}
      aria-label={ariaLabel || label}
      disabled={disabled}
      onClick={() => !disabled && onChange(!checked)}
      className={`inline-flex shrink-0 items-center gap-2 text-left disabled:cursor-not-allowed disabled:opacity-50 ${className}`}
    >
      <span
        className={`flex h-4 w-4 shrink-0 items-center justify-center rounded-[5px] border transition ${
          active
            ? 'border-emerald-500 bg-emerald-500 text-black shadow-xs shadow-emerald-500/20'
            : 'border-neutral-300 bg-white text-transparent hover:border-neutral-400 dark:border-white/20 dark:bg-[#18181D] dark:hover:border-white/35'
        }`}
      >
        {indeterminate ? (
          <Minus className="h-3 w-3 stroke-[2.6]" />
        ) : checked ? (
          <Check className="h-3 w-3 stroke-[2.6]" />
        ) : null}
      </span>
      {label && (
        <span className="select-none text-xs text-neutral-700 dark:text-neutral-200">{label}</span>
      )}
    </button>
  );
}
