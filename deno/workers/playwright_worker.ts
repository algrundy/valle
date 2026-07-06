import { chromium, Browser } from "npm:playwright";

const proxy = Deno.env.get("GUMBOT_PROXY") ?? "http://mitmproxy:8080";
const port = Number(Deno.env.get("GUMBOT_WORKER_PORT") ?? "7777");

const browser: Browser = await chromium.launch({
  headless: true,
  proxy: {
    server: process.env.MITM_PROXY_URL ?? "http://mitmproxy:8080",
  },
});

Deno.serve({ port }, async (req) => {
  const url = new URL(req.url);

  if (req.method === "POST" && url.pathname === "/capture") {
    const job = await req.json();

    const context = await browser.newContext({
      ignoreHTTPSErrors: true,
    });

    try {
      const start = performance.now();

      const page = await context.newPage();

      await page.goto(job.url, {
        waitUntil: "domcontentloaded",
        timeout: job.timeout_ms ?? 10_000,
      });

      await page.waitForTimeout(job.settle_ms ?? 500);
      console.log(
        `capture ${job.url} took ${Math.round(performance.now() - start)}ms`,
      );

      return Response.json({
        ok: true,
        session_id: job.session_id,
        url: job.url,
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
    } finally {
      await context.close();
    }
  }

  if (req.method === "GET" && url.pathname === "/health") {
    return Response.json({ ok: true });
  }

  return new Response("not found", { status: 404 });
});
