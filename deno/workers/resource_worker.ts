const proxy = Deno.env.get("GUMBOT_PROXY") ?? "http://capture-proxy:8080";
const port = Number(Deno.env.get("GUMBOT_WORKER_PORT") ?? "7778");

Deno.serve({ port }, async (req) => {
  const url = new URL(req.url);

  if (req.method === "POST" && url.pathname === "/fetch") {
    const job = await req.json();

    try {
      const start = performance.now();

      const controller = new AbortController();

      const timeout = setTimeout(
        () => controller.abort(),
        job.timeout_ms ?? 15000,
      );

      const response = await fetch(job.url, {
        method: job.method ?? "GET",

        headers: {
          "User-Agent": "Gumbot/0.1 (+https://gumshoe.local)",
          Accept:
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
          "Accept-Language": "en-US,en;q=0.9",
          ...(job.headers ?? {}),
        },

        redirect: "follow",

        signal: controller.signal,

        client: Deno.createHttpClient({
          proxy: {
            url: proxy,
          },
        }),
      });

      clearTimeout(timeout);

      const body = await response.arrayBuffer();

      console.log(
        `fetch ${job.url} -> ${response.status} (${body.byteLength} bytes) in ${Math.round(
          performance.now() - start,
        )}ms`,
      );

      return Response.json({
        ok: true,
        session_id: job.session_id,
        url: response.url,
        status: response.status,
        content_type: response.headers.get("content-type"),
        bytes: body.byteLength,
      });
    } catch (err) {
      return Response.json(
        {
          ok: false,
          session_id: job.session_id,
          error: String(err),
        },
        { status: 500 },
      );
    }
  }

  if (req.method === "GET" && url.pathname === "/health") {
    return Response.json({ ok: true });
  }

  return new Response("not found", { status: 404 });
});
