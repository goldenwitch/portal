# Rust Cloudflare board

This is the Cloudflare edge adapter for `portal-board`. It is a Rust Worker
compiled to WebAssembly with `workers-rs`, using SQLite-backed Durable Objects
for the opaque board state.

One Worker hostname is the public board surface. The Worker maps logical board
endpoint identities to Durable Object instances internally. Do not run a VM,
container, database, or one public server per endpoint.

## Prerequisites

- a Cloudflare account with the Workers free allocation available;
- Rust and the `wasm32-unknown-unknown` target;
- Node.js and npm for Wrangler;
- a Cloudflare login available to Wrangler.

```sh
rustup target add wasm32-unknown-unknown
npx wrangler login
npx wrangler whoami
```

## Deploy

Run from this directory:

```sh
npx wrangler deploy --dry-run
npx wrangler deploy
```

The Wrangler build command installs `worker-build`, compiles the Rust Worker to
Wasm, bundles it, and applies the Durable Object migration. `workers_dev = true`
produces a `workers.dev` hostname. Wrangler prints the hostname after deploy;
a custom domain is optional.

The repository CI job runs this same deployment boundary. Pull requests run a
Wrangler dry-run; every push to `main` and every manual workflow run on `main`
deploys the production Worker and applies its Durable Object migration. Add
these repository secrets before enabling the production path:

- `CLOUDFLARE_ACCOUNT_ID`: the target Cloudflare account id;
- `CLOUDFLARE_API_TOKEN`: an API token scoped to that account with permission
  to edit Workers Scripts and apply the Durable Object migration.

One successful Worker deployment updates all 16 logical default board
identities because they are Durable Objects in the same bound namespace. CI
does not maintain 16 public servers or 16 separate deployments.

The public surface is:

```text
POST https://<worker-host>/board/v1/endpoint/<logical-id>/post
POST https://<worker-host>/board/v1/endpoint/<logical-id>/read
```

Use the one Worker hostname as the board host in Portal configuration. The
logical endpoint identities are internal Durable Object names; users do not
choose a fleet of public board servers.

## Safe validation

Deploy the isolated Durable Object namespace before testing writes and reads:

```sh
npx wrangler deploy --config wrangler.synthetic.toml
```

Use the synthetic hostname for round-trip checks. Keep production data out of
write tests: a post replaces the selected slot in the selected logical board
object. The synthetic deployment uses the same Rust Worker source with separate
Worker and Durable Object names.

For local development:

```sh
npx wrangler dev
```

For deployed diagnostics:

```sh
npx wrangler tail portal-board
```

## What is free

This deployment uses Cloudflare edge compute and SQLite-backed Durable Objects
instead of a VM or hosted database. It is the low-cost/free deployment path
used by Portal; Cloudflare account quotas and current plan limits still apply.

The board is intentionally opaque and anonymous. Packet authentication,
channel identity, quorum, and tunnel authorization remain Portal concerns above
this Worker.

This Worker is a transport adapter. Its snapshot encoding is an adapter detail;
the transport-neutral `portal-board` crate does not depend on protobuf or
Cloudflare APIs.
