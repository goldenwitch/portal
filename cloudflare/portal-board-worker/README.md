# Portal Cloudflare board

This Worker provides the anonymous board transport for the 16 known Portal board servers. Each server is a Durable Object with one opaque current value.

The Worker understands only:

```text
POST /board/v1/endpoint/{0..15}/post
POST /board/v1/endpoint/{0..15}/read
```

`post` attempts to replace the current bytes. `read` returns a snapshot. The Worker does not decrypt, parse, authenticate, order, or reconstruct packets. Those responsibilities remain in the minted Portal channel and its runtime.

## Deploy

Install dependencies and run the dry checks from this directory:

```sh
npm install
npm run check
```

Deploy after authenticating Wrangler to the intended Cloudflare account:

```sh
npx wrangler deploy
```

The resulting Worker URL can be placed in the 16-server Portal composition. A single Worker deployment provides 16 independent Durable Object locations; the endpoint index remains the public server identity, while the content stays opaque.

## Synthetic validation

The production board must only receive the read-only HTTP/3 availability probe because a post replaces the current Portal value. The optional synthetic deployment uses the same Worker source and a separate Durable Object namespace, so it can safely exercise opaque post/read round-trips:

```sh
npx wrangler deploy --config wrangler.synthetic.toml
```

Configure the resulting host as the `PORTAL_BOARD_SYNTHETIC_HOST` repository variable. Configure the production host as `PORTAL_BOARD_HOST`. The scheduled [Cloudflare board synthetic workflow](../../.github/workflows/cloudflare-board-synthetic.yml) then probes every endpoint over HTTP/3 every 15 minutes. The workflow never deploys Workers and does not use HTTP/1.1 as a fallback.