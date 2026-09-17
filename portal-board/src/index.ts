const BOARD_ENDPOINT_COUNT = 16;
const MAX_PACKET_BYTES = 256 * 1024;
const CURRENT_VALUE_KEY = "current";

interface Env {
  BOARD_ENDPOINT: DurableObjectNamespace<BoardEndpoint>;
}

function endpointIndex(path: string): number | null {
  const match = path.match(/^\/board\/v1\/endpoint\/(\d{1,2})\/(post|read)$/);
  if (!match) {
    return null;
  }
  const index = Number(match[1]);
  return Number.isInteger(index) && index >= 0 && index < BOARD_ENDPOINT_COUNT
    ? index
    : null;
}

function operation(path: string): "post" | "read" | null {
  const match = path.match(/^\/board\/v1\/endpoint\/\d{1,2}\/(post|read)$/);
  return match?.[1] === "post" || match?.[1] === "read" ? match[1] : null;
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    const index = endpointIndex(url.pathname);
    const action = operation(url.pathname);
    if (index === null || action === null) {
      return new Response("not found", { status: 404 });
    }
    if (request.method !== "POST") {
      return new Response("method not allowed", { status: 405 });
    }

    const id = env.BOARD_ENDPOINT.idFromName(`board-${index.toString().padStart(2, "0")}`);
    const endpoint = env.BOARD_ENDPOINT.get(id);
    return endpoint.fetch(new Request(`https://board.internal/${action}`, request));
  },
};

export class BoardEndpoint {
  constructor(private readonly state: DurableObjectState) {}

  async fetch(request: Request): Promise<Response> {
    if (request.method !== "POST") {
      return new Response("method not allowed", { status: 405 });
    }

    if (new URL(request.url).pathname === "/post") {
      const body = await request.arrayBuffer();
      if (body.byteLength > MAX_PACKET_BYTES) {
        return new Response("packet too large", { status: 413 });
      }
      await this.state.storage.put(CURRENT_VALUE_KEY, body);
      return new Response(null, { status: 204 });
    }

    if (new URL(request.url).pathname === "/read") {
      const body = await this.state.storage.get<ArrayBuffer>(CURRENT_VALUE_KEY);
      return body === undefined
        ? new Response(null, { status: 204 })
        : new Response(body, {
            status: 200,
            headers: { "content-type": "application/octet-stream" },
          });
    }

    return new Response("not found", { status: 404 });
  }
}