try {
  const theme = localStorage.getItem('refract_theme');
  if (theme === 'light' || theme === 'dark') document.documentElement.dataset.theme = theme;

  const info = JSON.parse(localStorage.getItem('refract_offline_site_info') || 'null');
  if (info && typeof info === 'object') {
    if (typeof info.name === 'string' && info.name) {
      document.getElementById('brand').textContent = info.name;
      document.title = `${info.name} · 暂时无法连接`;
    }
    if (typeof info.contact === 'string' && info.contact) {
      document.getElementById('contact-text').textContent = info.contact;
      document.getElementById('contact').hidden = false;
    }
    if (typeof info.syncedAt === 'string') {
      const syncedAt = new Date(info.syncedAt);
      if (Number.isFinite(syncedAt.getTime())) {
        const time = document.getElementById('sync-time');
        time.dateTime = syncedAt.toISOString();
        time.textContent = syncedAt.toLocaleString('zh-CN', { hour12: false });
        document.getElementById('sync').hidden = false;
      }
    }
    if (typeof info.statusPage === 'string' && info.statusPage) {
      const url = new URL(info.statusPage);
      if (['http:', 'https:'].includes(url.protocol) && !url.username && !url.password) {
        const link = document.getElementById('status-page');
        link.href = url.href;
        link.hidden = false;
        document.getElementById('offline-message').textContent =
          '当前无法确认服务状态。你可以重试，或前往备用公告页查看进展。';
      }
    }
  }
} catch {
  // The page still offers a retry if local storage is unavailable.
}

document.getElementById('retry').addEventListener('click', () => window.location.reload());
