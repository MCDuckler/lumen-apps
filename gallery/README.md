# Gallery site

The public half of Photoshopper3000's galleries: a small Cloudflare Worker that shows albums you
publish from the app. The app puts the pictures into a storage bucket (R2), the Worker serves
them. There is no database, nothing can be uploaded through the site, and there is no list of
galleries: one is found only by its link, which carries eight random characters.

Cloudflare's free plan is enough to start: 10 GB of storage, no charge for traffic.

## Set it up once

You need a Cloudflare account and [Node.js](https://nodejs.org).

```bash
cd gallery
npm install
npx wrangler login
npx wrangler r2 bucket create photoshopper-gallery
npx wrangler deploy
```

`deploy` prints the address of your site, `https://gallery.<your-name>.workers.dev`.

Then make a key for the app: Cloudflare dashboard → R2 → **Manage API tokens** → Create, with
*Object Read & Write* for the `photoshopper-gallery` bucket only.

In Photoshopper3000, open **Settings → Galleries** and fill in:

| Field | Value |
| --- | --- |
| Storage address | `https://<account id>.r2.cloudflarestorage.com` |
| Access key, secret | from the key you just made |
| Bucket | `photoshopper-gallery` |
| Gallery address | what `deploy` printed |

The app tries the storage before it saves anything. The secret stays on your computer, in a file
only you can read.

## What is where

```
/g/<link>/                 the page
/g/<link>/manifest.json    the list of photos, kept for 60 seconds
/g/<link>/t/<name>.webp    small pictures (512 px)
/g/<link>/w/<name>.jpg     large pictures (2048 px)
/g/<link>/f/<name>.jpg     full size, only if you allow downloads
```

An edited photo gets a new name, so pictures can be cached for a year.

## Good to know

- Full-size downloads take nearly all of the space: 1500 photos are about 8 GB with them and
  250 MB without.
- Taking a gallery offline deletes its files. The page stops working within a minute; a picture
  someone already opened can stay in Cloudflare's cache for longer.
- Anyone who has the link can see the gallery.

## Work on the site

`npx wrangler dev` runs it on your computer with a storage bucket of its own;
`npm run typecheck` checks the Worker.
