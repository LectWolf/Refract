import { useEffect, useState } from 'react';

const probePath = '/_refract/latency';
const imageProbePath = '/_refract/latency.gif';
const timeoutMs = 2500;
const sampleCount = 3;

export function endpointProbeUrl(address: string): string | null {
  try {
    const url = new URL(address);
    if (url.username || url.password) return null;
    if (url.protocol !== 'https:' && url.origin !== window.location.origin) return null;
    if (url.protocol !== 'https:' && url.protocol !== 'http:') return null;
    return new URL(probePath, url.origin).href;
  } catch {
    return null;
  }
}

function probeImage(url: URL, signal: AbortSignal): Promise<boolean> {
  if (signal.aborted) return Promise.resolve(false);
  const src = new URL(url);
  src.pathname = imageProbePath;
  return new Promise((resolve) => {
    const image = new Image();
    const finish = (ok: boolean) => {
      signal.removeEventListener('abort', abort);
      image.onload = null;
      image.onerror = null;
      image.removeAttribute('src');
      resolve(ok);
    };
    const abort = () => finish(false);
    image.crossOrigin = 'anonymous';
    image.referrerPolicy = 'no-referrer';
    image.onload = () => finish(image.naturalWidth === 1 && image.naturalHeight === 1);
    image.onerror = abort;
    signal.addEventListener('abort', abort, { once: true });
    image.src = src.href;
  });
}

async function probeLatency(url: string, signal: AbortSignal): Promise<number | null> {
  const samples: number[] = [];
  for (let index = 0; index < sampleCount && !signal.aborted; index++) {
    const request = new URL(url);
    request.searchParams.set('t', `${Date.now()}-${index}`);
    const start = performance.now();
    const sampleSignal = AbortSignal.any([signal, AbortSignal.timeout(timeoutMs)]);
    try {
      if (request.origin !== window.location.origin) {
        if (!await probeImage(request, sampleSignal)) {
          if (!samples.length) return null;
          break;
        }
      } else {
        const response = await fetch(request, {
          cache: 'no-store', credentials: 'omit', redirect: 'error', referrerPolicy: 'no-referrer', signal: sampleSignal,
        });
        if (response.status !== 204 || response.headers.get('X-Refract-Latency') !== '1') return null;
      }
      samples.push(performance.now() - start);
    } catch {
      if (signal.aborted || samples.length === 0) return null;
      break;
    }
  }
  if (!samples.length) return null;
  samples.sort((a, b) => a - b);
  const lower = samples[Math.floor((samples.length - 1) / 2)];
  const upper = samples[Math.floor(samples.length / 2)];
  return Math.max(1, Math.round((lower + upper) / 2));
}

export function useEndpointLatency(urls: readonly string[], enabled: boolean) {
  const [generation, setGeneration] = useState(0);
  const [run, setRun] = useState<{
    urls: readonly string[];
    generation: number;
    values: Record<string, number | null>;
  }>();

  useEffect(() => {
    if (!enabled || !urls.length) return;
    const controller = new AbortController();
    const { signal } = controller;
    void Promise.all(urls.map(async (url) => {
      const latency = await probeLatency(url, signal);
      if (signal.aborted) return;
      setRun((previous) => ({
        urls,
        generation,
        values: {
          ...(previous?.urls === urls && previous.generation === generation ? previous.values : {}),
          [url]: latency,
        },
      }));
    }));
    return () => controller.abort();
  }, [enabled, urls, generation]);

  const values = run?.urls === urls && run.generation === generation ? run.values : {};
  return {
    values,
    measuring: enabled && urls.some((url) => !(url in values)),
    refresh: () => setGeneration((value) => value + 1),
  };
}
