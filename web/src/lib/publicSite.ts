import type { SiteSettings } from './types';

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
