import type { PublicCatalog, SiteSettings } from './types';

export function publicHttpUrl(value?: string): string | undefined {
  if (!value?.trim()) return undefined;
  try {
    const url = new URL(value.trim());
    if (['http:', 'https:'].includes(url.protocol) && !url.username && !url.password) {
      return url.href;
    }
  } catch {
    return undefined;
  }
}

export function availableCatalogGroups(catalog?: PublicCatalog | null) {
  return (catalog?.groups ?? []).filter((group) => group.available_models?.length);
}

export function catalogGroupUrl(slug: string) {
  return `/models?group=${encodeURIComponent(slug)}`;
}

export function publicImagePrice(catalog?: PublicCatalog | null) {
  let best: { nano: number; slug: string } | undefined;
  for (const group of availableCatalogGroups(catalog)) {
    const available = new Set(group.available_models);
    const rules = (catalog?.models ?? []).filter(({ rule }) =>
      rule.usage_scope !== 'upstream' && (!rule.group_ids?.length || rule.group_ids.includes(group.id ?? '')));
    for (const { model_id, rule } of rules) {
      if (rule.mode.mode !== 'per_image' || rule.time_windows?.length || rule.context_tiers?.length) continue;
      const matches = [model_id, ...(rule.model_aliases ?? [])].filter((id) => id.startsWith('gpt-image-') && available.has(id));
      const nano = Math.round(rule.mode.default_per_image_nano * group.rate_multiplier_bps / 10000);
      if (nano <= 0 || (best && best.nano <= nano)) continue;
      if (matches.some((id) => rule.group_ids?.length || !rules.some((entry) =>
        entry.rule.group_ids?.length && (entry.model_id === id || entry.rule.model_aliases?.includes(id))))) {
        best = { nano, slug: group.slug };
      }
    }
  }
  return best;
}

export function saveOfflineSiteInfo(site: SiteSettings) {
  try {
    localStorage.setItem('refract_offline_site_info', JSON.stringify({
      name: site.site_name?.trim().slice(0, 120),
      statusPage: publicHttpUrl(site.status_page_url),
      contact: site.contact_text?.trim().slice(0, 500),
      syncedAt: new Date().toISOString(),
    }));
  } catch {
    // Browsing with storage disabled should still work online.
  }
}
