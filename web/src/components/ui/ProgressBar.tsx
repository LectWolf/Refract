export function ProgressBar({ label, value, valueText, className = 'w-full', fillClassName = 'bg-emerald-500' }: {
  label: string;
  value: number;
  valueText?: string;
  className?: string;
  fillClassName?: string;
}) {
  const percent = Math.max(0, Math.min(100, value));
  return (
    <span role="progressbar" aria-label={label} aria-valuenow={Math.round(percent)} aria-valuetext={valueText}
      className={`block h-1.5 shrink-0 overflow-hidden rounded-full bg-neutral-200 dark:bg-white/10 ${className}`}>
      <span className={`block h-full transition-[width] duration-300 motion-reduce:transition-none ${fillClassName}`}
        style={{ width: `${percent}%` }} />
    </span>
  );
}
