import { useCallback, useEffect, useState } from 'react';

export function normalizeRoutePath(raw: string): string {
  const clean = raw.split('?')[0].split('#')[0] || '/';
  if (clean.length > 1 && clean.endsWith('/')) {
    return clean.slice(0, -1);
  }
  return clean;
}

export function useRouter() {
  const [path, setPath] = useState<string>(() =>
    normalizeRoutePath(window.location.pathname),
  );

  useEffect(() => {
    const onPop = () => {
      setPath(normalizeRoutePath(window.location.pathname));
    };
    window.addEventListener('popstate', onPop);
    return () => window.removeEventListener('popstate', onPop);
  }, []);

  const navigate = useCallback((to: string, replace = false) => {
    const next = normalizeRoutePath(to);
    if (next === normalizeRoutePath(window.location.pathname)) {
      setPath(next);
      return;
    }
    if (replace) {
      window.history.replaceState(null, '', next);
    } else {
      window.history.pushState(null, '', next);
    }
    setPath(next);
    window.scrollTo({ top: 0, behavior: 'auto' });
  }, []);

  return { path, navigate };
}
