/// <reference types="vite/client" />

import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App';
import { ConsoleErrorBoundary } from './components/ConsoleErrorBoundary';
import './index.css';

if (import.meta.env.PROD && 'serviceWorker' in navigator) {
  void navigator.serviceWorker.register('/refract-offline-worker.js').catch(() => {});
}

window.addEventListener('vite:preloadError', (event) => {
  try {
    const key = 'refract_preload_retry_at';
    const now = Date.now();
    const lastRetry = Number(sessionStorage.getItem(key) ?? 0);
    if (now - lastRetry < 60_000 || !navigator.onLine) return;
    sessionStorage.setItem(key, String(now));
  } catch {
    return;
  }
  event.preventDefault();
  window.location.reload();
});

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <ConsoleErrorBoundary><App /></ConsoleErrorBoundary>
  </StrictMode>,
);
