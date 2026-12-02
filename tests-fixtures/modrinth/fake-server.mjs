// Faux Modrinth de test : serveur HTTP (API v2, CDN, fautes injectables). Aucune dépendance.
import http from 'node:http';
import { buildCatalog, buildHomeMod, buildMrpack } from './catalog.mjs';

const TAMPER = (buf) => {
  const b = Buffer.from(buf);
  b[b.length - 1] ^= 0xff;
  return b;
};

export const MRPACK_NAME = 'cubelink-test-pack-1.0.0.mrpack';

/** Crée le serveur (non démarré). `server.state` : état de test. */
export function createServer() {
  const catalog = buildCatalog();
  const home = buildHomeMod();
  let base = '';
  let mrpack = null;
  const log = [];
  const newFaults = () => ({ rateLimit: null, error: null, slowMs: 0, tamper: false });
  let faults = newFaults();

  const versionJson = (m) => ({
    id: m.versionId,
    project_id: m.projectId,
    name: `${m.title} ${m.version}`,
    version_number: m.version,
    game_versions: [m.gameVersion],
    version_type: 'release',
    loaders: [m.loader],
    featured: true,
    status: 'listed',
    date_published: '2024-01-01T00:00:00Z',
    downloads: m.downloads,
    files: [
      {
        hashes: { sha1: m.sha1, sha512: m.sha512 },
        url: `${base}/cdn/${m.filename}`,
        filename: m.filename,
        primary: true,
        size: m.jar.length,
      },
    ],
    dependencies: m.deps.map((p) => ({ version_id: null, project_id: p, file_name: null, dependency_type: 'required' })),
  });

  const findProject = (key) => catalog.find((m) => m.projectId === key || m.slug === key);
  const findByHash = (h, algo) => catalog.find((m) => (algo === 'sha512' ? m.sha512 : m.sha1) === String(h).toLowerCase());

  const send = (res, status, body, headers = {}) => {
    const isBuf = Buffer.isBuffer(body);
    const data = isBuf ? body : Buffer.from(typeof body === 'string' ? body : JSON.stringify(body));
    res.writeHead(status, {
      'Content-Type': isBuf ? 'application/octet-stream' : 'application/json; charset=utf-8',
      'Content-Length': data.length,
      ...headers,
    });
    res.end(data);
  };

  // consomme une faute à compteur ; renvoie la config si elle s'applique
  const take = (key) => {
    const f = faults[key];
    if (!f) return null;
    if (f.count != null) {
      if (f.count <= 0) return null;
      f.count -= 1;
    }
    return f;
  };

  const readBody = (req) =>
    new Promise((resolve, reject) => {
      const chunks = [];
      req.on('data', (c) => chunks.push(c));
      req.on('end', () => resolve(Buffer.concat(chunks)));
      req.on('error', reject);
    });

  const handler = async (req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    const p = url.pathname;
    const entry = { method: req.method, path: p, query: url.search, ua: req.headers['user-agent'] || '' };

    if (p === '/__state' && req.method === 'GET') {
      return send(res, 200, { requests: log, faults, catalog: catalog.map((m) => ({ projectId: m.projectId, slug: m.slug, filename: m.filename, sha1: m.sha1, sha256: m.sha256 })), home: { filename: home.filename, sha1: home.sha1, sha256: home.sha256 }, mrpack: MRPACK_NAME });
    }
    if (p === '/__control' && req.method === 'POST') {
      let cfg;
      try {
        cfg = JSON.parse((await readBody(req)).toString() || '{}');
      } catch {
        return send(res, 400, { error: 'json invalide' });
      }
      if (cfg.reset) {
        faults = newFaults();
        log.length = 0;
      }
      // rateLimit: {count?, retryAfter?} | null ; error: {count?, status?} | null ; slowMs: n ; tamper: bool
      for (const k of ['rateLimit', 'error']) {
        if (k in cfg) faults[k] = cfg[k] ? { count: null, ...cfg[k] } : null;
      }
      if ('slowMs' in cfg) faults.slowMs = Number(cfg.slowMs) || 0;
      if ('tamper' in cfg) faults.tamper = !!cfg.tamper;
      return send(res, 200, { ok: true, faults });
    }

    log.push(entry);
    const isCdn = p.startsWith('/cdn/');
    if (!isCdn && !p.startsWith('/v2/')) return send(res, 404, { error: 'not_found' });

    if (faults.slowMs) await new Promise((r) => setTimeout(r, faults.slowMs));
    const rl = take('rateLimit');
    if (rl) {
      entry.fault = 'rate_limit';
      return send(res, 429, { error: 'ratelimit' }, { 'Retry-After': String(rl.retryAfter ?? 1), 'X-Ratelimit-Remaining': '0' });
    }
    const er = take('error');
    if (er) {
      entry.fault = 'error';
      return send(res, er.status ?? 500, { error: 'fault_injected' });
    }

    if (isCdn) {
      const name = decodeURIComponent(p.slice(5));
      let body = null;
      const m = catalog.find((c) => c.filename === name);
      if (m) body = m.jar;
      else if (name === MRPACK_NAME) body = mrpack;
      else if (name === home.filename) body = null; // le mod maison n'est pas distribué
      if (!body) return send(res, 404, { error: 'not_found' });
      if (faults.tamper && !name.endsWith('.mrpack')) {
        entry.fault = 'tamper';
        body = TAMPER(body);
      }
      return send(res, 200, body);
    }

    const route = p.slice(3); // retire /v2
    if (req.method === 'GET' && route === '/search') {
      const q = (url.searchParams.get('query') || '').toLowerCase();
      let groups = [];
      try {
        groups = JSON.parse(url.searchParams.get('facets') || '[]');
      } catch {
        return send(res, 400, { error: 'invalid_input', description: 'facets invalides' });
      }
      const limit = Math.min(Number(url.searchParams.get('limit') ?? 10) || 10, 100);
      const offset = Number(url.searchParams.get('offset') ?? 0) || 0;
      const match = (m, f) => {
        const [k, v] = String(f).split(':');
        if (k === 'versions') return m.gameVersion === v;
        if (k === 'categories') return m.loader === v;
        if (k === 'project_type') return v === 'mod';
        return false;
      };
      const all = catalog.filter(
        (m) => (!q || `${m.slug} ${m.title} ${m.description}`.toLowerCase().includes(q)) && groups.every((g) => g.some((f) => match(m, f))),
      );
      const hits = all.slice(offset, offset + limit).map((m) => ({
        project_id: m.projectId,
        project_type: 'mod',
        slug: m.slug,
        author: m.author,
        title: m.title,
        description: m.description,
        categories: [m.loader],
        versions: [m.gameVersion],
        downloads: m.downloads,
        icon_url: null,
        latest_version: m.gameVersion,
      }));
      return send(res, 200, { hits, offset, limit, total_hits: all.length });
    }
    let mt = route.match(/^\/project\/([^/]+)\/version$/);
    if (req.method === 'GET' && mt) {
      const m = findProject(decodeURIComponent(mt[1]));
      if (!m) return send(res, 404, { error: 'not_found' });
      const arr = (k) => {
        const v = url.searchParams.get(k);
        return v ? JSON.parse(v) : null;
      };
      let gv, ld;
      try {
        gv = arr('game_versions');
        ld = arr('loaders');
      } catch {
        return send(res, 400, { error: 'invalid_input' });
      }
      const ok = (!gv || gv.includes(m.gameVersion)) && (!ld || ld.includes(m.loader));
      return send(res, 200, ok ? [versionJson(m)] : []);
    }
    mt = route.match(/^\/version_file\/([^/]+)$/);
    if (req.method === 'GET' && mt) {
      const m = findByHash(decodeURIComponent(mt[1]), url.searchParams.get('algorithm') || 'sha1');
      return m ? send(res, 200, versionJson(m)) : send(res, 404, { error: 'not_found', description: 'Specified version file does not exist' });
    }
    if (req.method === 'POST' && route === '/version_files') {
      let b;
      try {
        b = JSON.parse((await readBody(req)).toString());
      } catch {
        return send(res, 400, { error: 'invalid_input' });
      }
      const out = {};
      for (const h of b.hashes || []) {
        const m = findByHash(h, b.algorithm || 'sha1');
        if (m) out[h] = versionJson(m);
      }
      return send(res, 200, out);
    }
    return send(res, 404, { error: 'not_found' });
  };

  const server = http.createServer((req, res) => {
    handler(req, res).catch((e) => send(res, 500, { error: String(e) }));
  });
  server.catalog = catalog;
  server.home = home;

  /** Démarre sur 127.0.0.1:port (0 = libre) ; renvoie {port, base}. */
  server.start = (port = 0) =>
    new Promise((resolve) => {
      server.listen(port, '127.0.0.1', () => {
        const pt = server.address().port;
        base = `http://127.0.0.1:${pt}`;
        mrpack = buildMrpack(catalog, base);
        resolve({ port: pt, base });
      });
    });
  return server;
}
