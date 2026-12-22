import { ChevronLeft, ChevronRight, ChevronsLeft, ChevronsRight, MoreHorizontal } from 'lucide-react';
import { Select } from './Select';
import { Tooltip } from './Tooltip';

export type PaginationToken = number | 'ellipsis-left' | 'ellipsis-right';

/**
 * Generates compact, predictable page tokens matching:
 * - current=2,  total=55 -> [1, 2, 3, 4, 'ellipsis-right', 55]
 * - current=6,  total=55 -> [1, 'ellipsis-left', 4, 5, 6, 7, 8, 'ellipsis-right', 55]
 * - current=53, total=55 -> [1, 'ellipsis-left', 51, 52, 53, 54, 55]
 */
export function buildPaginationTokens(current: number, total: number): PaginationToken[] {
  const safeTotal = Math.max(1, Math.floor(total));
  if (safeTotal <= 1) return [1];
  const safeCur = Math.max(1, Math.min(safeTotal, Math.floor(current)));

  if (safeTotal <= 7) {
    return Array.from({ length: safeTotal }, (_, i) => i + 1);
  }

  let start = Math.max(2, safeCur - 2);
  let end = Math.min(safeTotal - 1, safeCur + 2);

  if (start === 3) start = 2;
  if (end === safeTotal - 2) end = safeTotal - 1;

  const tokens: PaginationToken[] = [1];
  if (start > 2) tokens.push('ellipsis-left');
  for (let p = start; p <= end; p += 1) {
    tokens.push(p);
  }
  if (end < safeTotal - 1) tokens.push('ellipsis-right');
  tokens.push(safeTotal);
  return tokens;
}

interface PaginationProps {
  page: number;
  totalPages: number;
  totalItems: number;
  unitLabel?: string;
  pageSize?: number;
  pageSizeOptions?: number[];
  onPageChange: (nextPage: number) => void;
  onPageSizeChange?: (nextSize: number) => void;
  className?: string;
}

export function Pagination({
  page,
  totalPages,
  totalItems,
  unitLabel = '条',
  pageSize,
  pageSizeOptions = [20, 50, 100],
  onPageChange,
  onPageSizeChange,
  className = '',
}: PaginationProps) {
  const safeTotal = Math.max(1, totalPages);
  if (safeTotal <= 1 && !(pageSize && onPageSizeChange && totalItems > Math.min(...pageSizeOptions))) {
    return null;
  }
  const safePage = Math.max(1, Math.min(safeTotal, page));
  const tokens = buildPaginationTokens(safePage, safeTotal);

  return (
    <div
      className={`flex flex-wrap items-center justify-between gap-3 border-t border-neutral-200/70 bg-[#F8F9FA]/70 px-4 py-2.5 text-xs dark:border-white/8 dark:bg-[#141417] ${className}`}
    >
      <div className="flex items-center gap-2 text-neutral-500 dark:text-neutral-400">
        <span>
          共 <strong className="font-mono-num text-neutral-800 dark:text-neutral-200">{totalItems}</strong>{' '}
          {unitLabel}
        </span>
        {pageSize !== undefined && onPageSizeChange && (
          <>
            <span className="text-neutral-300 dark:text-white/15">|</span>
            <span>每页</span>
            <div className="w-22">
              <Select
                size="xs"
                value={String(pageSize)}
                onChange={(v) => onPageSizeChange(Number(v))}
                options={pageSizeOptions.map((n) => ({ value: String(n), label: `${n} 条` }))}
              />
            </div>
          </>
        )}
      </div>

      <div className="flex flex-wrap items-center gap-1">
        <Tooltip content="上一页" disabled={safePage <= 1}>
          <button
            type="button"
            disabled={safePage <= 1}
            onClick={() => onPageChange(Math.max(1, safePage - 1))}
            aria-label="上一页"
            className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-neutral-200/90 bg-white text-neutral-600 transition hover:border-neutral-300 hover:bg-neutral-50 disabled:cursor-not-allowed disabled:opacity-40 dark:border-white/10 dark:bg-[#1A1B20] dark:text-neutral-300 dark:hover:border-white/20 dark:hover:bg-[#23242B]"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
          </button>
        </Tooltip>

        {tokens.map((tok) => {
          if (tok === 'ellipsis-left' || tok === 'ellipsis-right') {
            const isLeft = tok === 'ellipsis-left';
            const jumpTo = isLeft ? Math.max(1, safePage - 5) : Math.min(safeTotal, safePage + 5);
            return (
              <Tooltip key={tok} content={isLeft ? '向前 5 页' : '向后 5 页'}>
                <button
                  type="button"
                  onClick={() => onPageChange(jumpTo)}
                  aria-label={isLeft ? '向前 5 页' : '向后 5 页'}
                  className="group inline-flex h-7 w-7 items-center justify-center rounded-lg text-neutral-400 transition hover:bg-emerald-500/10 hover:text-emerald-600 dark:text-neutral-500 dark:hover:bg-emerald-500/15 dark:hover:text-emerald-300"
                >
                  <MoreHorizontal className="h-3.5 w-3.5 group-hover:hidden" />
                  {isLeft ? (
                    <ChevronsLeft className="hidden h-3.5 w-3.5 group-hover:block" />
                  ) : (
                    <ChevronsRight className="hidden h-3.5 w-3.5 group-hover:block" />
                  )}
                </button>
              </Tooltip>
            );
          }

          const active = tok === safePage;
          return (
            <button
              key={tok}
              type="button"
              onClick={() => onPageChange(tok)}
              aria-current={active ? 'page' : undefined}
              className={`font-mono-num inline-flex h-7 min-w-7 items-center justify-center rounded-lg border px-2 text-[11px] transition ${
                active
                  ? 'border-emerald-500/45 bg-emerald-500/12 font-semibold text-emerald-700 shadow-2xs dark:border-emerald-400/40 dark:bg-emerald-500/20 dark:text-emerald-300'
                  : 'border-transparent text-neutral-600 hover:border-neutral-200/80 hover:bg-neutral-100 hover:text-neutral-900 dark:text-neutral-400 dark:hover:border-white/10 dark:hover:bg-white/6 dark:hover:text-neutral-100'
              }`}
            >
              {tok}
            </button>
          );
        })}

        <Tooltip content="下一页" disabled={safePage >= safeTotal}>
          <button
            type="button"
            disabled={safePage >= safeTotal}
            onClick={() => onPageChange(Math.min(safeTotal, safePage + 1))}
            aria-label="下一页"
            className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-neutral-200/90 bg-white text-neutral-600 transition hover:border-neutral-300 hover:bg-neutral-50 disabled:cursor-not-allowed disabled:opacity-40 dark:border-white/10 dark:bg-[#1A1B20] dark:text-neutral-300 dark:hover:border-white/20 dark:hover:bg-[#23242B]"
          >
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
        </Tooltip>
      </div>
    </div>
  );
}
