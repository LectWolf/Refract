export interface StudioWorkRefImage {
  name: string;
  src: string;
}

export interface StudioAgentReference extends StudioWorkRefImage {
  id: string;
}

export interface StudioWorkItem {
  id: string;
  prompt: string;
  refinedPrompt?: string;
  model: string;
  size: string;
  quality: string;
  complexity?: string;
  aspectRatio?: string;
  outputFormat?: string;
  background?: string;
  moderation?: string;
  resolution?: string;
  thinkingLevel?: string;
  favorite?: boolean;
  source?: 'studio' | 'agent';
  status?: 'completed' | 'failed';
  errorMessage?: string;
  requestedCount?: number;
  referenceImages?: StudioWorkRefImage[];
  imageDataUrl: string;
  keyName: string;
  latencyMs: number;
  createdAt: string;
}

const DB_NAME = 'refract_creative_studio_v1';
const STORE_NAME = 'works';
const AGENT_DB_NAME = 'refract_studio_agent';
const AGENT_REFERENCE_STORE = 'references';

function openDb(name = DB_NAME, storeName = STORE_NAME): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(name, 1);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(storeName)) {
        db.createObjectStore(storeName, { keyPath: 'id' });
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

export async function listStudioAgentReferences(ids: string[]): Promise<StudioAgentReference[]> {
  if (!ids.length) return [];
  const db = await openDb(AGENT_DB_NAME, AGENT_REFERENCE_STORE);
  try {
    return await new Promise((resolve, reject) => {
      const tx = db.transaction(AGENT_REFERENCE_STORE, 'readonly');
      const store = tx.objectStore(AGENT_REFERENCE_STORE);
      const requests = ids.map((id) => store.get(id));
      tx.oncomplete = () => resolve(requests.flatMap((request) => request.result ? [request.result] : []));
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

export async function saveStudioAgentReferences(images: StudioAgentReference[], keepIds: string[]): Promise<void> {
  const db = await openDb(AGENT_DB_NAME, AGENT_REFERENCE_STORE);
  try {
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(AGENT_REFERENCE_STORE, 'readwrite');
      const store = tx.objectStore(AGENT_REFERENCE_STORE);
      const keep = new Set(keepIds);
      for (const image of images) store.put(image);
      const cursor = store.openKeyCursor();
      cursor.onsuccess = () => {
        const entry = cursor.result;
        if (!entry) return;
        if (!keep.has(String(entry.primaryKey))) store.delete(entry.primaryKey);
        entry.continue();
      };
      tx.oncomplete = () => resolve();
      tx.onabort = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

export async function listStudioWorks(): Promise<StudioWorkItem[]> {
  try {
    const db = await openDb();
    return await new Promise((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, 'readonly');
      const req = tx.objectStore(STORE_NAME).getAll();
      req.onsuccess = () => {
        const items = (req.result as StudioWorkItem[]).sort((a, b) =>
          b.createdAt.localeCompare(a.createdAt),
        );
        resolve(items);
      };
      req.onerror = () => reject(req.error);
    });
  } catch {
    return [];
  }
}

export async function saveStudioWork(item: StudioWorkItem): Promise<void> {
  const db = await openDb();
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, 'readwrite');
    tx.objectStore(STORE_NAME).put(item);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

export async function restoreStudioWorks(items: StudioWorkItem[]): Promise<void> {
  if (items.length === 0) return;
  const db = await openDb();
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, 'readwrite');
    const store = tx.objectStore(STORE_NAME);
    for (const item of items) {
      store.put(item);
    }
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

export async function deleteStudioWork(id: string): Promise<void> {
  const db = await openDb();
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, 'readwrite');
    tx.objectStore(STORE_NAME).delete(id);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

export async function clearStudioWorks(): Promise<void> {
  const db = await openDb();
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, 'readwrite');
    tx.objectStore(STORE_NAME).clear();
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

export async function toggleStudioWorkFavorite(id: string): Promise<boolean> {
  const items = await listStudioWorks();
  const target = items.find((x) => x.id === id);
  if (!target) return false;
  const next = !target.favorite;
  await saveStudioWork({ ...target, favorite: next });
  return next;
}
