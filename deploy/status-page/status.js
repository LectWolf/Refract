const rows = Array.from(document.querySelectorAll('.endpoint'));
const summary = document.querySelector('#summary');
const refresh = document.querySelector('#refresh');

async function showConnection() {
  try {
    const response = await fetch('/connection.json', { cache: 'no-store', credentials: 'omit', signal: AbortSignal.timeout(4000) });
    if (!response.ok) return;
    const { ip, region } = await response.json();
    if (typeof ip !== 'string' || !ip) return;
    document.querySelector('#visitor-ip').textContent = ip;
    if (typeof region === 'string' && region) {
      document.querySelector('#visitor-region').textContent = region;
      document.querySelector('#visitor-location').hidden = false;
    }
    document.querySelector('#connection').hidden = false;
  } catch {
    // The node list remains available if connection details cannot be loaded.
  }
}

async function probe(origin, path) {
  const start = performance.now();
  try {
    const response = await fetch(new URL(path, origin), {
      cache: 'no-store',
      credentials: 'omit',
      redirect: 'error',
      signal: AbortSignal.timeout(5500),
    });
    return { response, elapsed: Math.max(1, Math.round(performance.now() - start)) };
  } catch {
    return null;
  }
}

async function measure(row) {
  const origin = row.querySelector('.destination').origin;
  const state = row.querySelector('.state');
  const latency = row.querySelector('.latency');
  state.textContent = '测速中';
  state.removeAttribute('data-tone');
  latency.textContent = '—';

  const [edge, gateway] = await Promise.all([
    probe(origin, '/_refract/latency'),
    probe(origin, '/readyz'),
  ]);
  const edgeVerified = edge?.response.status === 204 && edge.response.headers.get('X-Refract-Latency') === '1';
  const ready = gateway?.response.status === 200;
  if (edgeVerified || ready) {
    latency.textContent = `${edgeVerified ? edge.elapsed : gateway.elapsed} ms`;
  }
  state.textContent = ready ? '可用' : edgeVerified || gateway ? '网关异常' : '连接失败';
  state.dataset.tone = ready ? 'ok' : 'warn';
  return ready;
}

async function refreshStatus() {
  refresh.disabled = true;
  summary.textContent = '正在检测各入口…';
  try {
    const results = await Promise.all(rows.map(measure));
    const available = results.filter(Boolean).length;
    summary.textContent = `${available}/${rows.length} 个入口可用 · ${new Date().toLocaleTimeString('zh-CN', { hour12: false })}`;
  } finally {
    refresh.disabled = false;
  }
}

refresh.hidden = false;
refresh.addEventListener('click', refreshStatus);
refreshStatus();
showConnection();
