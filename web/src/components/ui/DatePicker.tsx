import { Calendar, ChevronLeft, ChevronRight } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';

interface DatePickerProps {
  value: string; // YYYY-MM-DD
  onChange: (value: string) => void;
  placeholder?: string;
  className?: string;
}

function parseYmd(str: string): Date {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(str.trim());
  if (m) {
    const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
    if (!Number.isNaN(d.getTime())) return d;
  }
  return new Date();
}

function formatYmd(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

export function DatePicker({
  value,
  onChange,
  placeholder = '选择日期',
  className = '',
}: DatePickerProps) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popupRef = useRef<HTMLDivElement | null>(null);
  const [coords, setCoords] = useState<{ top: number; left: number }>({ top: 0, left: 0 });

  const selectedDate = useMemo(() => parseYmd(value), [value]);
  const [viewYear, setViewYear] = useState(() => selectedDate.getFullYear());
  const [viewMonth, setViewMonth] = useState(() => selectedDate.getMonth());

  useEffect(() => {
    if (!open) return;
    const d = parseYmd(value);
    setViewYear(d.getFullYear());
    setViewMonth(d.getMonth());
    const updatePos = () => {
      const rect = triggerRef.current?.getBoundingClientRect();
      if (!rect) return;
      const popW = 264;
      const popH = 296;
      const vw = document.documentElement.clientWidth;
      const vh = window.innerHeight;
      const left = Math.min(Math.max(8, vw - popW - 8), Math.max(8, rect.left));
      const top =
        rect.bottom + popH + 8 <= vh
          ? rect.bottom + 6
          : Math.max(8, rect.top - popH - 6);
      setCoords({ top, left });
    };
    updatePos();

    const onDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (triggerRef.current?.contains(target) || popupRef.current?.contains(target)) {
        return;
      }
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKey);
    window.addEventListener('resize', updatePos);
    window.addEventListener('scroll', updatePos, true);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('resize', updatePos);
      window.removeEventListener('scroll', updatePos, true);
    };
  }, [open, value]);

  const calendarCells = useMemo(() => {
    const firstDay = new Date(viewYear, viewMonth, 1);
    const startOffset = (firstDay.getDay() + 6) % 7; // Monday = 0
    const daysInMonth = new Date(viewYear, viewMonth + 1, 0).getDate();
    const cells: Array<{ dateStr: string; day: number; inMonth: boolean }> = [];

    const prevMonthLastDay = new Date(viewYear, viewMonth, 0).getDate();
    for (let i = startOffset - 1; i >= 0; i--) {
      const d = new Date(viewYear, viewMonth - 1, prevMonthLastDay - i);
      cells.push({ dateStr: formatYmd(d), day: d.getDate(), inMonth: false });
    }
    for (let day = 1; day <= daysInMonth; day++) {
      const d = new Date(viewYear, viewMonth, day);
      cells.push({ dateStr: formatYmd(d), day, inMonth: true });
    }
    while (cells.length % 7 !== 0) {
      const nextIdx = cells.length - startOffset - daysInMonth + 1;
      const d = new Date(viewYear, viewMonth + 1, nextIdx);
      cells.push({ dateStr: formatYmd(d), day: d.getDate(), inMonth: false });
    }
    return cells;
  }, [viewYear, viewMonth]);

  const todayStr = useMemo(() => formatYmd(new Date()), []);

  const stepMonth = (delta: number) => {
    const next = new Date(viewYear, viewMonth + delta, 1);
    setViewYear(next.getFullYear());
    setViewMonth(next.getMonth());
  };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        onClick={() => setOpen((v) => !v)}
        className={`input-field font-mono-num flex h-9 w-full items-center justify-between gap-2 px-2.5 text-left text-xs ${className}`}
      >
        <span className={value ? 'text-neutral-900 dark:text-neutral-100' : 'text-neutral-400'}>
          {value ? value.replace(/-/g, '/') : placeholder}
        </span>
        <Calendar className="h-3.5 w-3.5 shrink-0 text-neutral-400" />
      </button>

      {open &&
        createPortal(
          <div
            ref={popupRef}
            data-datepicker-portal="true"
            style={{ top: coords.top, left: coords.left }}
            className="fixed z-[9998] w-[264px] rounded-2xl border border-neutral-200/90 bg-white p-3 shadow-2xl backdrop-blur-xl dark:border-white/12 dark:bg-[#17181E]"
          >
            <div className="mb-2.5 flex items-center justify-between">
              <button
                type="button"
                onClick={() => stepMonth(-1)}
                aria-label="上个月"
                className="flex h-7 w-7 items-center justify-center rounded-lg text-neutral-500 transition hover:bg-neutral-100 hover:text-neutral-900 dark:text-neutral-400 dark:hover:bg-white/8 dark:hover:text-white"
              >
                <ChevronLeft className="h-3.5 w-3.5" />
              </button>
              <span className="font-mono-num text-xs font-semibold text-neutral-900 dark:text-neutral-100">
                {viewYear} 年 {String(viewMonth + 1).padStart(2, '0')} 月
              </span>
              <button
                type="button"
                onClick={() => stepMonth(1)}
                aria-label="下个月"
                className="flex h-7 w-7 items-center justify-center rounded-lg text-neutral-500 transition hover:bg-neutral-100 hover:text-neutral-900 dark:text-neutral-400 dark:hover:bg-white/8 dark:hover:text-white"
              >
                <ChevronRight className="h-3.5 w-3.5" />
              </button>
            </div>

            <div className="mb-1 grid grid-cols-7 text-center text-[10px] font-medium text-neutral-400">
              {['一', '二', '三', '四', '五', '六', '日'].map((wd) => (
                <div key={wd} className="py-1">
                  {wd}
                </div>
              ))}
            </div>

            <div className="grid grid-cols-7 gap-0.5">
              {calendarCells.map((cell) => {
                const isSelected = cell.dateStr === value;
                const isToday = cell.dateStr === todayStr;
                return (
                  <button
                    key={cell.dateStr}
                    type="button"
                    onClick={() => {
                      onChange(cell.dateStr);
                      setOpen(false);
                    }}
                    className={`font-mono-num flex h-8 w-full items-center justify-center rounded-lg text-[11px] transition ${
                      isSelected
                        ? 'bg-emerald-500 font-semibold text-white shadow-xs'
                        : isToday
                          ? 'border border-emerald-500/45 bg-emerald-500/10 font-semibold text-emerald-700 dark:text-emerald-300'
                          : cell.inMonth
                            ? 'text-neutral-800 hover:bg-neutral-100 dark:text-neutral-200 dark:hover:bg-white/8'
                            : 'text-neutral-400/60 hover:bg-neutral-100/60 dark:text-neutral-600 dark:hover:bg-white/5'
                    }`}
                  >
                    {cell.day}
                  </button>
                );
              })}
            </div>

            <div className="mt-2.5 flex items-center justify-between border-t border-neutral-200/70 pt-2 dark:border-white/8">
              <button
                type="button"
                onClick={() => {
                  onChange(todayStr);
                  setOpen(false);
                }}
                className="text-[11px] font-medium text-emerald-600 transition hover:text-emerald-500 dark:text-emerald-400"
              >
                选择今天
              </button>
              <button
                type="button"
                onClick={() => setOpen(false)}
                className="text-[11px] text-neutral-400 transition hover:text-neutral-700 dark:hover:text-neutral-200"
              >
                关闭
              </button>
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
