const nodes = ['japan', 'chicago'];
const heartbeatTimeout = 45_000;
const failoverDelay = 5 * 60_000;
const leaseDuration = 75_000;

export default {
  async fetch(request, env) {
    const node = new URL(request.url).pathname.slice(1);
    const key = node === 'japan' ? env.JAPAN_KEY : env.CHICAGO_KEY;
    if (!nodes.includes(node) || !key || request.headers.get('Authorization') !== `Bearer ${key}`) {
      return new Response(null, { status: 404 });
    }
    if (!['GET', 'POST'].includes(request.method)) {
      return new Response(null, { status: 405, headers: { Allow: 'GET, POST' } });
    }
    // All lease decisions are serialized by a single Durable Object.
    return env.WITNESS.get(env.WITNESS.idFromName('refract')).fetch(request);
  },
};

export class Witness {
  constructor(state, env) {
    this.storage = state.storage;
    this.env = env;
  }

  async fetch(request) {
    const now = Date.now();
    const node = new URL(request.url).pathname.slice(1);
    const armed = this.env?.HA_ARMED === '1';
    const records = await this.storage.transaction(async tx => {
      return tx.get([...nodes, 'lease']);
    });
    if (request.method === 'POST') {
      // The agent only submits a small fixed set of booleans and the DB role.
      if (Number(request.headers.get('Content-Length')) > 256) {
        return new Response(null, { status: 413 });
      }
      const raw = await request.text();
      if (raw.length > 256) return new Response(null, { status: 413 });
      let body;
      try { body = JSON.parse(raw); } catch { return new Response(null, { status: 400 }); }
      if (!body || !['primary', 'standby', 'unavailable'].includes(body.database)
        || typeof body.ready !== 'boolean' || typeof body.streaming !== 'boolean') {
        return new Response(null, { status: 400 });
      }
      const report = {
        database: body.database,
        ready: body.ready,
        streaming: body.streaming,
        receivedAt: now,
        guarded: body.guarded === true,
        storage: body.storage === 'logical' ? 'logical' : 'physical',
        maintenance: body.maintenance === true,
      };
      const committed = await this.storage.transaction(async tx => {
        const state = await tx.get([...nodes, 'lease']);
        const previous = state.get(node);
        if (previous && previous.receivedAt > now) return state;
        if (report.streaming && report.database === 'standby') report.lastStreamAt = now;
        else if (report.database === 'standby' && previous?.storage === report.storage) {
          report.lastStreamAt = previous.lastStreamAt ?? null;
        } else report.lastStreamAt = null;
        await tx.put(node, report);
        state.set(node, report);
        const japan = state.get('japan');
        let lease = state.get('lease');
        if (!armed || !report.guarded) return state;
        if (!lease && node === 'japan' && report.database === 'primary') {
          lease = { owner: 'japan', generation: 1, expiresAt: 0, origin: 'japan' };
        }
        const japaneseDown = japan?.guarded && japan.storage === report.storage
          && now - japan.receivedAt >= failoverDelay;
        const standbyWasFollowing = report.lastStreamAt !== null
          && japan && report.lastStreamAt >= japan.receivedAt - heartbeatTimeout;
        if (lease?.owner === 'japan' && node === 'chicago' && japaneseDown
          && !report.maintenance && lease.expiresAt <= now && standbyWasFollowing && report.database === 'standby') {
          lease = { ...lease, owner: 'chicago', generation: lease.generation + 1, expiresAt: 0 };
        }
        if (lease?.owner === node) {
          lease.expiresAt = now + leaseDuration;
          await tx.put('lease', lease);
          state.set('lease', lease);
        }
        return state;
      });
      for (const [key, value] of committed) records.set(key, value);
      const lease = records.get('lease');
      if (armed && node === 'chicago' && body.publish === true && report.guarded && !report.maintenance
        && report.database === 'primary' && lease?.owner === node && lease.origin !== node
        && (body.generation === lease.generation || (body.generation == null && body.storage == null))
        && lease.expiresAt > Date.now() + 10_000) {
        if (!await this.publishChicago()) return new Response(null, { status: 502 });
        const published = await this.storage.transaction(async tx => {
          const latest = await tx.get('lease');
          if (latest?.owner !== node || latest.generation !== lease.generation || latest.expiresAt <= Date.now()) {
            return latest;
          }
          const updated = { ...latest, origin: node };
          await tx.put('lease', updated);
          return updated;
        });
        records.set('lease', published);
      }
    }
    const status = Object.fromEntries(nodes.map(node => {
      const last = records.get(node);
      return [node, last ? { ...last, fresh: now - last.receivedAt < heartbeatTimeout } : null];
    }));
    const lastJapanHeartbeat = status.japan?.receivedAt;
    const remainingMs = lastJapanHeartbeat === undefined
      ? null
      : Math.max(0, failoverDelay - Math.max(0, now - lastJapanHeartbeat));
    const lease = records.get('lease');
    return Response.json({
      mode: armed ? 'armed' : 'observe',
      nodes: status,
      lease: armed && lease ? {
        owner: lease.owner,
        generation: lease.generation,
        origin: lease.origin,
        remainingMs: Math.max(0, lease.expiresAt - Date.now()),
      } : null,
      failover: {
        delayMs: failoverDelay,
        remainingMs,
        timeoutReached: remainingMs === 0,
      },
    }, { headers: { 'Cache-Control': 'no-store' } });
  }

  async publishChicago() {
    const { DNS_TOKEN, DNS_ZONE, DNS_RECORD, JAPAN_IP, CHICAGO_IP } = this.env;
    const url = `https://api.cloudflare.com/client/v4/zones/${DNS_ZONE}/dns_records/${DNS_RECORD}`;
    const headers = { Authorization: `Bearer ${DNS_TOKEN}`, 'Content-Type': 'application/json' };
    try {
      const previous = await fetch(url, { headers, signal: AbortSignal.timeout(3500) });
      if (!previous.ok) return false;
      const { result: record } = await previous.json();
      if (record?.name !== 'sub.mcii.cc' || record.type !== 'A' || record.proxied) return false;
      if (record.content === CHICAGO_IP) return true;
      if (record.content !== JAPAN_IP) return false;
      const reply = await fetch(url, {
        method: 'PATCH', headers, body: JSON.stringify({ content: CHICAGO_IP }),
        signal: AbortSignal.timeout(3500),
      });
      return reply.ok && (await reply.json()).result?.content === CHICAGO_IP;
    } catch {
      return false;
    }
  }
}
