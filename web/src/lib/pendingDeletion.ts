import { useSyncExternalStore } from 'react';
import type { ToastAction } from '../components/ui/Toast';
import { getAdminToken, normalizeErrorMessage } from './api';

export const UNDO_WINDOW_MS = 6500;

type Notify = (message: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
const listeners = new Set<() => void>();
let pending = new Set<string>();
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
};
const snapshot = () => pending;

export function usePendingDeletions() {
  return useSyncExternalStore(subscribe, snapshot);
}

export function scheduleDeletion({
  keys, label, remove, refresh, notify,
}: {
  keys: string[];
  label: string;
  remove: () => Promise<unknown>;
  refresh: () => void | Promise<void>;
  notify: Notify;
}) {
  if (keys.length === 0 || keys.some((key) => pending.has(key))) return;
  const session = getAdminToken();
  const update = (next: Set<string>) => {
    pending = next;
    listeners.forEach((listener) => listener());
  };
  const release = () => update(new Set([...pending].filter((key) => !keys.includes(key))));
  let started = false;
  update(new Set([...pending, ...keys]));
  const timer = window.setTimeout(async () => {
    started = true;
    if (getAdminToken() !== session) {
      release();
      return;
    }
    try {
      await remove();
      notify(`已删除${label}`, 'success');
    } catch (error) {
      notify(normalizeErrorMessage((error as Error).message), 'error');
    } finally {
      try {
        await refresh();
      } catch (error) {
        notify(normalizeErrorMessage((error as Error).message), 'error');
      } finally {
        release();
      }
    }
  }, UNDO_WINDOW_MS);
  notify(`即将删除${label}`, 'info', {
    label: '撤回',
    onClick: () => {
      if (started) return;
      window.clearTimeout(timer);
      release();
      notify('已撤回删除', 'success');
    },
  });
}

export async function deleteSelected(ids: string[], remove: (id: string) => Promise<unknown>) {
  const results = await Promise.allSettled(ids.map(remove));
  const failures = results.filter(({ status }) => status === 'rejected').length;
  if (failures) throw new Error(`已删除 ${ids.length - failures} 项，${failures} 项删除失败`);
}
