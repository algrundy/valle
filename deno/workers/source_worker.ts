const port = Number(Deno.env.get("GUMBOT_FETCH_WORKER_PORT") ?? "7779");

const proxyUrl = Deno.env.get("GUMBOT_PROXY") ?? "http://capture-proxy:8080";

const maxClientFetches = Number(
  Deno.env.get("GUMBOT_HTTP_CLIENT_MAX_FETCHES") ?? "64",
);

const maxClientAgeMs = Number(
  Deno.env.get("GUMBOT_HTTP_CLIENT_MAX_AGE_MS") ?? `${10 * 60 * 1000}`,
);

type FetchKind = "resource" | "source";

type FetchJob = {
  session_id: string;
  url: string;

  kind?: FetchKind;
  source?: string;

  method?: "GET" | "HEAD";
  timeout_ms?: number;
  user_agent?: string;
  polite_delay_ms?: number;

  headers?: Record<string, string>;
};

type ClientSlot = {
  client: Deno.HttpClient;
  created_at: number;
  fetches: number;
};

let slot = newClient();

function newClient(): ClientSlot {
  return {
    client: Deno.createHttpClient({
      proxy: {
        url: proxyUrl,
      },
    }),
    created_at: Date.now(),
    fetches: 0,
  };
}

function getClient(): Deno.HttpClient {
  const age = Date.now() - slot.created_at;

  if (slot.fetches >= maxClientFetches || age >= maxClientAgeMs) {
    slot.client.close();
    slot = newClient();
  }

  slot.fetches += 1;
  return slot.client;
}

function sleep(ms: number) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function json(status: number, value: unknown): Response {
  return Response.json(value, { status });
}

function validateJob(job: FetchJob): string | null {
  if (!job.session_id) return "missing session_id";
  if (!job.url) return "missing url";

  try {
    const parsed = new URL(job.url);

    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return "url must be http or https";
    }
  } catch {
    return "invalid url";
  }

  if (job.method && job.method !== "GET" && job.method !== "HEAD") {
    return "method must be GET or HEAD";
  }

  if (job.kind && job.kind !== "resource" && job.kind !== "source") {
    return "kind must be resource or source";
  }

  return null;
}

function defaultAccept(kind: FetchKind): string {
  if (kind === "source") {
    return "application/zip,application/octet-stream,text/csv,application/json,text/plain,*/*";
  }

  return "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/png,image/jpeg,text/css,application/javascript,*/*;q=0.8";
}

async function drainBody(response: Response): Promise<number> {
  if (!response.body) return 0;

  let bytes = 0;

  for await (const chunk of response.body) {
    bytes += chunk.byteLength;
  }

  return bytes;
}

async function runFetch(job: FetchJob) {
  const kind: FetchKind = job.kind ?? "resource";
  const timeoutMs = job.timeout_ms ?? (kind === "source" ? 120_000 : 20_000);

  const startedAt = new Date().toISOString();
  const start = performance.now();

  if (job.polite_delay_ms && job.polite_delay_ms > 0) {
    const jitter = Math.floor(Math.random() * 750);
    await sleep(job.polite_delay_ms + jitter);
  }

  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), timeoutMs);

  try {
    const response = await fetch(job.url, {
      method: job.method ?? "GET",
      redirect: "follow",
      signal: controller.signal,
      client: getClient(),
      headers: {
        "User-Agent":
          job.user_agent ??
          "GumbotFetchWorker/0.1; respectful archival fetcher",
        Accept:
          job.headers?.Accept ?? job.headers?.accept ?? defaultAccept(kind),
        "Accept-Language": "en-US,en;q=0.9",

        // Capture hints for tee.py / capture-core.
        "X-Gumbot-Session-Id": job.session_id,
        "X-Gumbot-Fetch-Kind": kind,
        "X-Gumbot-Large-File": kind === "source" ? "true" : "false",

        ...(job.source ? { "X-Gumbot-Source": job.source } : {}),
        ...(job.headers ?? {}),
      },
    });

    const bytes = job.method === "HEAD" ? 0 : await drainBody(response);

    return {
      ok: response.ok,
      session_id: job.session_id,
      kind,
      source: job.source ?? null,
      url: job.url,
      final_url: response.url,
      status: response.status,
      content_type: response.headers.get("content-type"),
      content_length: response.headers.get("content-length"),
      bytes,
      captured_via_proxy: true,
      proxy: proxyUrl,
      started_at: startedAt,
      finished_at: new Date().toISOString(),
      elapsed_ms: Math.round(performance.now() - start),
    };
  } finally {
    clearTimeout(timeout);
  }
}

Deno.serve({ port }, async (req) => {
  const url = new URL(req.url);

  if (req.method === "GET" && url.pathname === "/health") {
    return Response.json({
      ok: true,
      worker: "gumbot-fetch",
      proxy: proxyUrl,
      client_fetches: slot.fetches,
      client_age_ms: Date.now() - slot.created_at,
    });
  }

  if (req.method === "POST" && url.pathname === "/fetch") {
    try {
      const job = (await req.json()) as FetchJob;

      const invalid = validateJob(job);
      if (invalid) return json(400, { ok: false, error: invalid });

      const result = await runFetch(job);

      console.log(
        `fetch kind=${result.kind} status=${result.status} bytes=${result.bytes} url=${job.url}`,
      );

      return Response.json(result, {
        status: result.ok ? 200 : 502,
      });
    } catch (err) {
      return json(500, {
        ok: false,
        error: err instanceof Error ? err.message : String(err),
      });
    }
  }

  return new Response("not found", { status: 404 });
});

addEventListener("unload", () => {
  slot.client.close();
});
