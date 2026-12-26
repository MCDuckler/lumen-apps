/**
 * Photoshopper3000 gallery Worker.
 *
 * Serves unlisted client galleries out of an R2 bucket that the local
 * Photoshopper3000 pushes to. There is no write path here, no database, and
 * no index of galleries — a gallery is reachable only by its slug, which
 * carries 8 random hex chars.
 *
 *   /g/<slug>/                 → static shell (SPA reads the manifest)
 *   /g/<slug>/manifest.json    → R2, short cache
 *   /g/<slug>/t/<stem>.webp    → R2, immutable
 *   /g/<slug>/w/<stem>.jpg     → R2, immutable
 *   /g/<slug>/f/<stem>.jpg     → R2, immutable, Content-Disposition: attachment
 */

interface Env {
  GALLERY: R2Bucket;
  ASSETS: Fetcher;
}

const SLUG_RE = /^[a-z0-9][a-z0-9-]{0,63}$/;
const NAME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;
const MEDIA_DIRS = new Set(['t', 'w', 'f']);

const CT: Record<string, string> = {
  webp: 'image/webp',
  jpg: 'image/jpeg',
  json: 'application/json',
};

function notFound(): Response {
  return new Response('Not found', {
    status: 404,
    headers: { 'content-type': 'text/plain; charset=utf-8', 'x-robots-tag': 'noindex' },
  });
}

/** Copy R2 metadata onto a response, preferring what the uploader set. */
function headersFor(obj: R2Object, key: string, download: boolean, name?: string): Headers {
  const h = new Headers();
  obj.writeHttpMetadata(h);
  h.set('etag', obj.httpEtag);
  if (!h.has('content-type')) {
    const ext = key.split('.').pop() ?? '';
    h.set('content-type', CT[ext] ?? 'application/octet-stream');
  }
  if (!h.has('cache-control')) {
    h.set('cache-control', key.endsWith('manifest.json')
      ? 'public, max-age=60, must-revalidate'
      : 'public, max-age=31536000, immutable');
  }
  // Unlisted means unlisted: keep every gallery URL out of search indexes.
  h.set('x-robots-tag', 'noindex, nofollow');
  if (download) {
    const filename = (name && NAME_RE.test(name) ? name : 'photo.jpg');
    h.set('content-disposition', `attachment; filename="${filename}"`);
  }
  return h;
}

async function serveObject(request: Request, env: Env, ctx: ExecutionContext, key: string, download: boolean): Promise<Response> {
  const url = new URL(request.url);
  const name = url.searchParams.get('name') ?? undefined;

  // Cache lookups keyed on the URL. Media keys are content-addressed, so a hit
  // here means we skip the R2 read (and its class-B operation) entirely.
  // Range requests bypass the cache — a stored full 200 must not be handed back
  // as if it answered a byte range.
  const range = request.headers.get('range');
  const cache = caches.default;
  const cacheKey = new Request(url.toString(), { method: 'GET' });
  if (!range) {
    const hit = await cache.match(cacheKey);
    if (hit) return hit;
  }
  const obj = await env.GALLERY.get(key, range ? { range: request.headers } : undefined);
  if (obj === null) return notFound();

  const headers = headersFor(obj, key, download, name);
  const partial = obj.range !== undefined && range !== null;
  if (partial) {
    const r = obj.range as { offset?: number; length?: number; suffix?: number };
    const size = obj.size;
    const offset = r.offset ?? (r.suffix ? size - r.suffix : 0);
    const length = r.length ?? size - offset;
    headers.set('content-range', `bytes ${offset}-${offset + length - 1}/${size}`);
    headers.set('accept-ranges', 'bytes');
    return new Response(obj.body, { status: 206, headers });
  }

  headers.set('accept-ranges', 'bytes');
  const body = obj.body;
  if (body === null) return new Response(null, { status: 304, headers });

  const [toCache, toClient] = body.tee();
  const response = new Response(toClient, { headers });
  ctx.waitUntil(cache.put(cacheKey, new Response(toCache, { headers })));
  return response;
}

export default {
  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    const url = new URL(request.url);
    if (request.method !== 'GET' && request.method !== 'HEAD') {
      return new Response('Method not allowed', { status: 405, headers: { allow: 'GET, HEAD' } });
    }

    const parts = url.pathname.split('/').filter(Boolean);   // ["g", slug, ...]
    if (parts[0] !== 'g') return env.ASSETS.fetch(request);

    const slug = parts[1] ?? '';
    if (!SLUG_RE.test(slug)) return notFound();

    // /g/<slug>/ and anything unrecognised under it → the SPA shell, which then
    // fetches ./manifest.json for itself. The trailing slash is mandatory: the
    // shell resolves manifest.json RELATIVE to the gallery path, and without it
    // that lands on /g/manifest.json.
    if (parts.length === 2) {
      if (!url.pathname.endsWith('/')) {
        url.pathname += '/';
        return Response.redirect(url.toString(), 301);
      }
      return env.ASSETS.fetch(new URL('/index.html', url).toString());
    }

    if (parts.length === 3 && parts[2] === 'manifest.json') {
      return serveObject(request, env, ctx, `g/${slug}/manifest.json`, false);
    }

    if (parts.length === 4 && MEDIA_DIRS.has(parts[2]) && NAME_RE.test(parts[3])) {
      const dir = parts[2];
      return serveObject(request, env, ctx, `g/${slug}/${dir}/${parts[3]}`, dir === 'f');
    }

    return env.ASSETS.fetch(new URL('/index.html', url).toString());
  },
};
