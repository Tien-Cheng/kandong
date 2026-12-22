import { beforeEach, describe, expect, it } from "vitest";
import { type Env, fenced, handle, quiet } from "../src/index";

const system = { version: "0.5.1", build: "120", macOS: "macOS 27.0.1 (26A434)", mac: "Mac15,3" };
const crash = {
	signature: "502ab6950a7ee761",
	title: "Crash: Unexpectedly found nil in AppDelegate.application(_:open:)",
	report: "Kandong 0.5.1 (120)\nCrashed thread:\n0   Kandong   AppDelegate.application(_:open:) (AppDelegate.swift:57)",
	occurrences: 2,
	system,
};

interface Call {
	url: string;
	body: Record<string, unknown>;
}

let calls: Call[];
let kv: Map<string, string>;
let allowed: boolean;
let github: (call: Call) => Response;

function env(overrides: Partial<Env> = {}): Env {
	return {
		GITHUB_TOKEN: "secret-token",
		GITHUB_REPO: "Tien-Cheng/kandong-reports",
		ACCEPTING_REPORTS: "true",
		CRASH_ISSUES: { get: async (key) => kv.get(key) ?? null, put: async (key, value) => void kv.set(key, value) },
		PER_IP_LIMITER: { limit: async () => ({ success: allowed }) },
		GLOBAL_LIMITER: { limit: async () => ({ success: true }) },
		...overrides,
	};
}

async function fetcher(input: string, init?: RequestInit): Promise<Response> {
	const call = { url: input, body: JSON.parse(String(init?.body)) };
	calls.push(call);
	expect((init?.headers as Record<string, string>).Authorization).toBe("Bearer secret-token");
	return github(call);
}

function post(path: string, body: unknown, userAgent = "Kandong/0.5.1"): Request {
	return new Request(`https://reports.test${path}`, {
		method: "POST",
		headers: { "User-Agent": userAgent, "CF-Connecting-IP": "203.0.113.9" },
		body: typeof body === "string" ? body : JSON.stringify(body),
	});
}

function created(number: number): Response {
	return Response.json({ number, html_url: `https://github.com/Tien-Cheng/kandong-reports/issues/${number}` }, { status: 201 });
}

beforeEach(() => {
	calls = [];
	kv = new Map();
	allowed = true;
	github = (call) => (call.url.endsWith("/comments") ? Response.json({}, { status: 201 }) : created(42));
});

describe("crash reports", () => {
	it("files a new crash as an issue and remembers it", async () => {
		const response = await handle(post("/v1/crash", { ...crash, note: "Opened a kandong:// link" }), env(), fetcher);
		expect(response.status).toBe(201);
		expect(await response.json()).toEqual({ issueURL: "https://github.com/Tien-Cheng/kandong-reports/issues/42" });
		expect(calls).toHaveLength(1);
		expect(calls[0].url).toBe("https://api.github.com/repos/Tien-Cheng/kandong-reports/issues");
		expect(calls[0].body.title).toBe(crash.title);
		expect(calls[0].body.labels).toEqual(["crash", "from-app"]);
		const body = calls[0].body.body as string;
		expect(body).toContain("> Opened a kandong:// link");
		expect(body).toContain("| Kandong | 0.5.1 (120) |");
		expect(body).toContain("```text\n" + crash.report + "\n```");
		expect(body).toContain("<!-- kandong-crash:502ab6950a7ee761 -->");
		expect(kv.get("502ab6950a7ee761")).toBe("42");
	});

	it("adds a repeat of a known crash to its issue", async () => {
		kv.set(crash.signature, "7");
		const response = await handle(post("/v1/crash", crash), env(), fetcher);
		expect(response.status).toBe(200);
		expect(await response.json()).toEqual({ issueURL: "https://github.com/Tien-Cheng/kandong-reports/issues/7" });
		expect(calls.map((call) => call.url)).toEqual(["https://api.github.com/repos/Tien-Cheng/kandong-reports/issues/7/comments"]);
		expect(calls[0].body.body).toContain("Happened again (2 times) on Kandong 0.5.1 (120) · macOS 27.0.1 (26A434) · Mac15,3.");
	});

	it("starts a new issue when the known one is gone", async () => {
		kv.set(crash.signature, "7");
		github = (call) => (call.url.endsWith("/comments") ? new Response("", { status: 404 }) : created(43));
		const response = await handle(post("/v1/crash", crash), env(), fetcher);
		expect(response.status).toBe(201);
		expect(kv.get(crash.signature)).toBe("43");
	});

	it("rejects incomplete crash reports", async () => {
		for (const bad of [{ ...crash, signature: "nope" }, { ...crash, occurrences: 0 }, { ...crash, system: { version: "1" } }, { ...crash, report: "" }]) {
			const response = await handle(post("/v1/crash", bad), env(), fetcher);
			expect(response.status).toBe(400);
		}
		expect(calls).toHaveLength(0);
	});
});

describe("feedback", () => {
	it("files feedback with labels for its kind", async () => {
		const response = await handle(post("/v1/feedback", { kind: "suggestion", title: "Show HSK level in History", details: "It'd help.", system: { ...system, backend: "Apple Intelligence" } }), env(), fetcher);
		expect(response.status).toBe(201);
		expect(calls[0].body.labels).toEqual(["feedback", "from-app", "enhancement"]);
		expect(calls[0].body.body).toContain("Kandong 0.5.1 (120) · macOS 27.0.1 (26A434) · Mac15,3 · Apple Intelligence");
		const problem = await handle(post("/v1/feedback", { kind: "problem", title: "x", details: "" }), env(), fetcher);
		expect(problem.status).toBe(201);
		expect(calls[1].body.labels).toEqual(["feedback", "from-app", "bug"]);
		expect(calls[1].body.body).toContain("_No details._");
	});

	it("adds the Lookup and where to reply only when they're given", async () => {
		await handle(post("/v1/feedback", { kind: "problem", title: "Wrong reading", details: "", contact: "jane@example.com", lookup: "Text: 银行 ```" }), env(), fetcher);
		expect(calls[0].body.body).toContain("**The Lookup:**\n````text\nText: 银行 ```\n````");
		expect(calls[0].body.body).toContain("**Reply to:** `jane@example.com`");
		await handle(post("/v1/feedback", { kind: "problem", title: "Wrong reading", details: "" }), env(), fetcher);
		expect(calls[1].body.body).not.toMatch(/Lookup:|Reply to/);
		const long = await handle(post("/v1/feedback", { kind: "problem", title: "x", details: "", contact: "x".repeat(255) }), env(), fetcher);
		expect(long.status).toBe(400);
	});

	it("keeps reports from mentioning people", async () => {
		await handle(post("/v1/feedback", { kind: "problem", title: "Ask @someone", details: "cc @octocat and me@example.com" }), env(), fetcher);
		expect(calls[0].body.title).toBe("Ask @​someone");
		expect(calls[0].body.body).not.toMatch(/@octocat/);
	});

	it("explains what's wrong with feedback", async () => {
		const long = await handle(post("/v1/feedback", { kind: "suggestion", title: "x".repeat(121), details: "" }), env(), fetcher);
		expect(long.status).toBe(400);
		expect(await long.json()).toEqual({ error: "Start with a line of up to 120 characters." });
		const kind = await handle(post("/v1/feedback", { kind: "rant", title: "x", details: "" }), env(), fetcher);
		expect(kind.status).toBe(400);
	});
});

describe("the relay", () => {
	it("turns away requests that don't come from Kandong", async () => {
		expect((await handle(post("/v1/feedback", { kind: "suggestion", title: "x" }, "curl/8"), env(), fetcher)).status).toBe(400);
		expect((await handle(new Request("https://reports.test/v1/feedback"), env(), fetcher)).status).toBe(405);
		expect((await handle(post("/v1/other", {}), env(), fetcher)).status).toBe(404);
		expect((await handle(post("/v1/feedback", "{not json"), env(), fetcher)).status).toBe(400);
		expect((await handle(post("/v1/feedback", "x".repeat(70_000)), env(), fetcher)).status).toBe(413);
		expect(calls).toHaveLength(0);
	});

	it("rate-limits", async () => {
		allowed = false;
		const response = await handle(post("/v1/crash", crash), env(), fetcher);
		expect(response.status).toBe(429);
		expect(calls).toHaveLength(0);
	});

	it("can be switched off", async () => {
		expect((await handle(post("/v1/crash", crash), env({ ACCEPTING_REPORTS: "false" }), fetcher)).status).toBe(503);
	});

	it("hides GitHub's errors", async () => {
		github = () => new Response("Bad credentials", { status: 401 });
		const response = await handle(post("/v1/crash", crash), env(), fetcher);
		expect(response.status).toBe(502);
		expect(await response.text()).not.toContain("credentials");
	});

	it("keeps reports inside their code fence", () => {
		expect(fenced("a ``` b")).toBe("````text\na ``` b\n````");
		expect(quiet("@a b@c.d @")).toBe("@​a b@​c.d @");
	});
});
