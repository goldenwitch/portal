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