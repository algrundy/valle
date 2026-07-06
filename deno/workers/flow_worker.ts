import { chromium, Browser, Page, BrowserContext } from "npm:playwright";
import YAML from "npm:yaml";

const port = Number(Deno.env.get("GUMBOT_FLOW_WORKER_PORT") ?? "7780");
const proxyUrl =
  Deno.env.get("MITM_PROXY_URL") ??
  Deno.env.get("GUMBOT_PROXY") ??
  "http://mitm:9080";

const browser: Browser = await chromium.launch({
  headless: true,
  args: [
    "--ignore-certificate-errors",
    "--ignore-certificate-errors-spki-list",
    "--allow-insecure-localhost",
  ],
});

type WaitUntil = "load" | "domcontentloaded" | "networkidle" | "commit";

type FlowInputValue = string | number | boolean | null;

type FlowJob = {
  session_id: string;
  flow_id?: string;
  source?: string;
  start_url?: string;
  inputs?: Record<string, FlowInputValue>;
  timeout_ms?: number;
  settle_ms?: number;
  user_agent?: string;
  headers?: Record<string, string>;
  steps: FlowStep[];
};

type ResultRange = {
  start: number;
  end: number;
};

type BaseStep = {
  id: string;
  action: string;
  capture?: boolean;
  capture_kind?: string;
  timeout_ms?: number;
  settle_ms?: number;
  wait_for_selector?: string;
};

type FlowStep = BaseStep & {
  url?: string;
  selector?: string;
  value?: string;
  name?: string;
  path?: string;
  attr?: string;
  wait_until?: WaitUntil;
  wait_for?: WaitUntil | string;
  indexes?: number[];
  range?: ResultRange;
  limit?: number;
};

type StepResult = {
  id: string;
  action: string;
  ok: boolean;
  url?: string;
  value?: string | null;
  values?: Array<string | null>;
  bytes?: number;
  indexes?: number[];
  error?: string;
};

type FlowResult = {
  ok: boolean;
  session_id: string;
  flow_id: string;
  source?: string;
  proxy: string;
  started_at: string;
  finished_at: string;
  elapsed_ms: number;
  steps: StepResult[];
};

function json(status: number, value: unknown): Response {
  return Response.json(value, { status });
}

function makeFlowId(): string {
  return crypto.randomUUID();
}

function validateJob(job: FlowJob): string | null {
  if (!job.session_id) return "missing session_id";
  if (!Array.isArray(job.steps) || job.steps.length === 0) {
    return "missing steps";
  }

  for (const [i, step] of job.steps.entries()) {
    if (!step.id) return `step ${i} missing id`;
    if (!step.action) return `step ${step.id} missing action`;

    if (
      step.action === "open_results" &&
      !step.indexes &&
      !step.range &&
      !step.limit
    ) {
      return `step ${step.id} open_results needs indexes, range, or limit`;
    }
  }

  return null;
}

function renderTemplate(
  value: string | undefined,
  job: FlowJob,
): string | undefined {
  if (value === undefined) return undefined;

  return value.replace(/\{\{\s*([\w.-]+)\s*\}\}/g, (_match, key: string) => {
    if (key === "start_url") return job.start_url ?? "";
    if (key === "session_id") return job.session_id;
    if (key === "flow_id") return job.flow_id ?? "";
    if (key === "source") return job.source ?? "";

    const input = job.inputs?.[key];
    return input === undefined || input === null ? "" : String(input);
  });
}

function waitUntilFrom(step: FlowStep): WaitUntil {
  return step.wait_until ?? "domcontentloaded";
}

function indexesFrom(step: FlowStep, total: number): number[] {
  let indexes: number[] = [];

  if (step.indexes?.length) {
    indexes = step.indexes;
  } else if (step.range) {
    const start = Math.max(1, step.range.start);
    const end = Math.min(total, step.range.end);
    for (let i = start; i <= end; i++) indexes.push(i);
  } else if (step.limit) {
    const end = Math.min(total, step.limit);
    for (let i = 1; i <= end; i++) indexes.push(i);
  }

  return indexes
    .filter((idx) => Number.isInteger(idx) && idx >= 1 && idx <= total)
    .filter((idx, pos, arr) => arr.indexOf(idx) === pos);
}

async function applyCaptureHeaders(
  page: Page,
  job: FlowJob,
  step: FlowStep,
  resultIndex?: number,
) {
  await page.setExtraHTTPHeaders({
    "X-Gumbot-Session-Id": job.session_id,
    "X-Gumbot-Flow-Id": job.flow_id ?? "",
    "X-Gumbot-Capture": step.capture ? "true" : "false",
    "X-Gumbot-Step-Id": step.id,
    "X-Gumbot-Capture-Kind": step.capture_kind ?? "flow_step",
    ...(job.source ? { "X-Gumbot-Source": job.source } : {}),
    ...(resultIndex !== undefined
      ? { "X-Gumbot-Result-Index": String(resultIndex) }
      : {}),
    ...(job.headers ?? {}),
  });
}

async function waitAfterAction(page: Page, step: FlowStep, job: FlowJob) {
  if (!step.wait_for) {
    await page.waitForTimeout(step.settle_ms ?? job.settle_ms ?? 250);
    return;
  }

  const selectorWait = step.wait_for_selector ?? step.wait_for;

  if (!selectorWait) {
    await page.waitForTimeout(step.settle_ms ?? job.settle_ms ?? 250);
    return;
  }

  if (
    step.wait_for === "load" ||
    step.wait_for === "domcontentloaded" ||
    step.wait_for === "networkidle"
  ) {
    await page.waitForLoadState(step.wait_for, {
      timeout: step.timeout_ms ?? job.timeout_ms ?? 15_000,
    });
    return;
  }

  await page.waitForSelector(step.wait_for, {
    timeout: step.timeout_ms ?? job.timeout_ms ?? 15_000,
  });
}

async function runGoto(
  page: Page,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  const url = renderTemplate(step.url ?? job.start_url, job);
  if (!url) throw new Error("goto needs url or job.start_url");

  await applyCaptureHeaders(page, job, step);
  await page.goto(url, {
    waitUntil: waitUntilFrom(step),
    timeout: step.timeout_ms ?? job.timeout_ms ?? 20_000,
  });
  await waitAfterAction(page, step, job);

  return { id: step.id, action: step.action, ok: true, url: page.url() };
}

async function runClick(
  page: Page,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  if (!step.selector) throw new Error("click needs selector");

  await applyCaptureHeaders(page, job, step);
  await page
    .locator(step.selector)
    .first()
    .click({
      timeout: step.timeout_ms ?? job.timeout_ms ?? 15_000,
    });
  await waitAfterAction(page, step, job);

  return { id: step.id, action: step.action, ok: true, url: page.url() };
}

async function runFill(
  page: Page,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  if (!step.selector) throw new Error("fill needs selector");
  const value = renderTemplate(step.value ?? "", job) ?? "";

  await applyCaptureHeaders(page, job, step);
  await page
    .locator(step.selector)
    .first()
    .fill(value, {
      timeout: step.timeout_ms ?? job.timeout_ms ?? 15_000,
    });

  return { id: step.id, action: step.action, ok: true, value };
}

async function runSelect(
  page: Page,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  if (!step.selector) throw new Error("select needs selector");
  const value = renderTemplate(step.value ?? "", job) ?? "";

  await applyCaptureHeaders(page, job, step);
  await page
    .locator(step.selector)
    .first()
    .selectOption(value, {
      timeout: step.timeout_ms ?? job.timeout_ms ?? 15_000,
    });

  return { id: step.id, action: step.action, ok: true, value };
}

async function runWaitForSelector(
  page: Page,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  if (!step.selector) throw new Error("wait_for_selector needs selector");

  await page.waitForSelector(step.selector, {
    timeout: step.timeout_ms ?? job.timeout_ms ?? 15_000,
  });

  return { id: step.id, action: step.action, ok: true };
}

async function runWaitForTimeout(step: FlowStep): Promise<StepResult> {
  const ms = Number(step.value ?? step.settle_ms ?? 500);
  await new Promise((resolve) => setTimeout(resolve, ms));
  return { id: step.id, action: step.action, ok: true, value: String(ms) };
}

async function runScreenshot(
  page: Page,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  const path = renderTemplate(
    step.path ?? `${job.session_id}-${step.id}.png`,
    job,
  )!;
  const bytes = await page.screenshot({ path, fullPage: true });
  return {
    id: step.id,
    action: step.action,
    ok: true,
    url: page.url(),
    bytes: bytes.byteLength,
  };
}

async function runExtractText(
  page: Page,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  if (!step.selector) throw new Error("extract_text needs selector");

  await applyCaptureHeaders(page, job, step);
  const value = await page
    .locator(step.selector)
    .first()
    .textContent({
      timeout: step.timeout_ms ?? job.timeout_ms ?? 15_000,
    });

  return { id: step.id, action: step.action, ok: true, value };
}

async function runExtractAttr(
  page: Page,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  if (!step.selector) throw new Error("extract_attr needs selector");
  if (!step.attr) throw new Error("extract_attr needs attr");

  await applyCaptureHeaders(page, job, step);
  const value = await page
    .locator(step.selector)
    .first()
    .getAttribute(step.attr, {
      timeout: step.timeout_ms ?? job.timeout_ms ?? 15_000,
    });

  return { id: step.id, action: step.action, ok: true, value };
}

async function collectResultHrefs(
  page: Page,
  selector: string,
): Promise<Array<string | null>> {
  return await page.locator(selector).evaluateAll((els) =>
    els.map((el) => {
      if (el instanceof HTMLAnchorElement) return el.href;
      const anchor = el.querySelector("a");
      return anchor instanceof HTMLAnchorElement ? anchor.href : null;
    }),
  );
}

async function runOpenResults(
  page: Page,
  context: BrowserContext,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  if (!step.selector) throw new Error("open_results needs selector");

  const baseUrl = page.url();
  const hrefs = await collectResultHrefs(page, step.selector);
  const indexes = indexesFrom(step, hrefs.length);
  const visited: string[] = [];

  for (const index of indexes) {
    await applyCaptureHeaders(page, job, step, index);

    const href = hrefs[index - 1];

    if (href) {
      const target = new URL(href, baseUrl).toString();
      await page.goto(target, {
        waitUntil: waitUntilFrom(step),
        timeout: step.timeout_ms ?? job.timeout_ms ?? 20_000,
      });
      await waitAfterAction(page, step, job);
      visited.push(page.url());
      await page.goto(baseUrl, {
        waitUntil: waitUntilFrom(step),
        timeout: step.timeout_ms ?? job.timeout_ms ?? 20_000,
      });
      await waitAfterAction(
        page,
        { ...step, wait_for: "domcontentloaded" },
        job,
      );
      continue;
    }

    // Fallback for JS-only rows/links: click the nth match, then return.
    await page
      .locator(step.selector)
      .nth(index - 1)
      .click({
        timeout: step.timeout_ms ?? job.timeout_ms ?? 15_000,
      });
    await waitAfterAction(page, step, job);
    visited.push(page.url());
    await page.goBack({
      waitUntil: "domcontentloaded",
      timeout: step.timeout_ms ?? job.timeout_ms ?? 20_000,
    });
    await waitAfterAction(page, { ...step, wait_for: "domcontentloaded" }, job);
  }

  // Keep context referenced so future variants can open result pages in separate tabs
  // without changing this action's call signature.
  void context;

  return {
    id: step.id,
    action: step.action,
    ok: true,
    url: page.url(),
    indexes,
    values: visited,
  };
}

async function runStep(
  page: Page,
  context: BrowserContext,
  job: FlowJob,
  step: FlowStep,
): Promise<StepResult> {
  switch (step.action) {
    case "goto":
      return await runGoto(page, job, step);
    case "click":
      return await runClick(page, job, step);
    case "fill":
      return await runFill(page, job, step);
    case "select":
      return await runSelect(page, job, step);
    case "wait_for_selector":
      return await runWaitForSelector(page, job, step);
    case "wait_for_timeout":
      return await runWaitForTimeout(step);
    case "screenshot":
      return await runScreenshot(page, job, step);
    case "extract_text":
      return await runExtractText(page, job, step);
    case "extract_attr":
      return await runExtractAttr(page, job, step);
    case "open_results":
      return await runOpenResults(page, context, job, step);
    default:
      throw new Error(`unknown action ${step.action}`);
  }
}

async function parseFlowJob(req: Request): Promise<FlowJob> {
  const contentType = req.headers.get("content-type") ?? "";
  const raw = await req.text();

  if (contentType.includes("yaml") || contentType.includes("x-yaml")) {
    return YAML.parse(raw) as FlowJob;
  }

  // Accept YAML anyway when the body clearly is not JSON. Nice for curl/tests.
  const trimmed = raw.trimStart();
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) {
    return YAML.parse(raw) as FlowJob;
  }

  return JSON.parse(raw) as FlowJob;
}

async function runFlow(job: FlowJob): Promise<FlowResult> {
  job.flow_id = job.flow_id ?? makeFlowId();

  const startedAt = new Date().toISOString();
  const start = performance.now();
  const results: StepResult[] = [];

  const context = await browser.newContext({
    ignoreHTTPSErrors: true,
    proxy: {
      server: proxyUrl,
    },
    userAgent: job.user_agent,
    extraHTTPHeaders: {
      "X-Gumbot-Session-Id": job.session_id,
      "X-Gumbot-Flow-Id": job.flow_id,
      ...(job.source ? { "X-Gumbot-Source": job.source } : {}),
      ...(job.headers ?? {}),
    },
  });

  try {
    const page = await context.newPage();

    for (const step of job.steps) {
      try {
        const result = await runStep(page, context, job, step);
        results.push(result);
        console.log(
          `flow=${job.flow_id} step=${step.id} action=${step.action} ok`,
        );
      } catch (err) {
        const error = err instanceof Error ? err.message : String(err);
        results.push({
          id: step.id,
          action: step.action,
          ok: false,
          url: page.url(),
          error,
        });
        throw err;
      }
    }

    return {
      ok: true,
      session_id: job.session_id,
      flow_id: job.flow_id,
      source: job.source,
      proxy: proxyUrl,
      started_at: startedAt,
      finished_at: new Date().toISOString(),
      elapsed_ms: Math.round(performance.now() - start),
      steps: results,
    };
  } catch (err) {
    return {
      ok: false,
      session_id: job.session_id,
      flow_id: job.flow_id,
      source: job.source,
      proxy: proxyUrl,
      started_at: startedAt,
      finished_at: new Date().toISOString(),
      elapsed_ms: Math.round(performance.now() - start),
      steps: results,
    };
  } finally {
    await context.close();
  }
}

Deno.serve({ port }, async (req) => {
  const url = new URL(req.url);

  if (req.method === "GET" && url.pathname === "/health") {
    return Response.json({
      ok: true,
      worker: "gumbot-flow",
      proxy: proxyUrl,
    });
  }

  if (req.method === "POST" && url.pathname === "/flow") {
    try {
      const job = await parseFlowJob(req);
      const invalid = validateJob(job);
      if (invalid) return json(400, { ok: false, error: invalid });

      const result = await runFlow(job);
      return Response.json(result, { status: result.ok ? 200 : 500 });
    } catch (err) {
      return json(500, {
        ok: false,
        error: err instanceof Error ? err.message : String(err),
      });
    }
  }

  return new Response("not found", { status: 404 });
});

addEventListener("unload", async () => {
  await browser.close();
});
