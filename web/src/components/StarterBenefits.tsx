import { Gift } from 'lucide-react';
import { formatCnyShort } from '../lib/format';
import { availableCatalogGroups, catalogGroupUrl } from '../lib/publicSite';
import type { PublicCatalog } from '../lib/types';

export function StarterBenefits({ catalog }: { catalog?: PublicCatalog | null }) {
  const credit = catalog?.site?.registration_enabled === true
    ? catalog.site.default_user_balance_nano_cny ?? 0 : 0;
  const freeGroups = availableCatalogGroups(catalog).filter((group) => group.rate_multiplier_bps === 0);
  if (credit <= 0 && freeGroups.length === 0) return null;

  return (
    <div className="flex items-start gap-3 rounded-xl border border-emerald-500/25 bg-emerald-500/8 px-3.5 py-3 text-sm dark:bg-emerald-500/9">
      <Gift aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-emerald-700 dark:text-emerald-300" />
      <div className="min-w-0 space-y-1.5">
        {credit > 0 && <p className="font-semibold text-emerald-900 dark:text-emerald-100">注册即送 <span className="font-mono-num">{formatCnyShort(credit)}</span> 体验额度</p>}
        {freeGroups.length > 0 && (
          <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1 text-xs text-neutral-600 dark:text-neutral-300">
            <span>免费分组</span>
            {freeGroups.map((group) => (
              <a key={group.slug} href={catalogGroupUrl(group.slug)} className="font-medium text-emerald-800 underline decoration-emerald-600/35 underline-offset-2 hover:decoration-current dark:text-emerald-300">
                {group.name}
              </a>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
