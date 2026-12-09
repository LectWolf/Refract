import type { ReactNode } from 'react';
import { Tooltip, type TooltipContentProps, type TooltipProps, type TooltipValueType } from 'recharts';

interface TooltipRow {
  id: string;
  label: ReactNode;
  value: ReactNode;
  color?: string;
}

export function ChartTooltipPanel({ title, detail, rows, footer }: {
  title: ReactNode;
  detail?: ReactNode;
  rows: TooltipRow[];
  footer?: ReactNode;
}) {
  return (
    <div role="tooltip" className="tooltip-surface min-w-28 max-w-64 px-2.5 py-2 text-[11px]">
      <div className="mb-1.5 flex items-baseline justify-between gap-3 text-[var(--text-secondary)]">
        <span>{title}</span>
        {detail != null && <span className="font-mono-num shrink-0">{detail}</span>}
      </div>
      <div className="space-y-1">
        {rows.map(({ id, label, value, color }) => (
          <div key={id} className="flex items-baseline justify-between gap-3">
            <span className="inline-flex items-center gap-1.5 text-[var(--text-secondary)]">
              {color && <span className="h-1.5 w-1.5 shrink-0 rounded-full" style={{ backgroundColor: color }} />}
              {label}
            </span>
            <strong className="font-mono-num shrink-0 font-semibold">{value}</strong>
          </div>
        ))}
      </div>
      {footer != null && <div className="mt-1.5 space-y-1 border-t border-[var(--border-hairline)] pt-1.5 text-[var(--text-secondary)]">{footer}</div>}
    </div>
  );
}

export function ChartTooltip({ content, cursor = { stroke: 'var(--border-strong)' }, formatValue = String, detail, ...props }: Pick<
  TooltipProps<TooltipValueType, string | number>, 'content' | 'cursor' | 'portal'
> & {
  formatValue?: (value: TooltipValueType) => ReactNode;
  detail?: (payload: TooltipContentProps['payload']) => ReactNode;
}) {
  return (
    <Tooltip
      {...props}
      cursor={cursor}
      isAnimationActive={false}
      wrapperStyle={{ zIndex: 20 }}
      content={content ?? (({ active, label, payload }) => active && payload.length > 0 ? (
        <ChartTooltipPanel
          title={label}
          detail={detail?.(payload)}
          rows={payload.map((entry) => ({
            id: entry.graphicalItemId,
            label: entry.name,
            value: entry.value == null ? '—' : formatValue(entry.value),
            color: entry.color,
          }))}
        />
      ) : null)}
    />
  );
}
