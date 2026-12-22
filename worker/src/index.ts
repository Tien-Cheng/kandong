// Kandong's report relay. The app posts crash reports (after the user agrees) and feedback here,
// and this files them as issues on GITHUB_REPO (a private repo), so no GitHub token ships in the app.
// Repeats of a known crash (same signature) become comments on its issue.
// See docs/adr/0012-feedback-through-a-relay.md.

export interface Env {
	GITHUB_TOKEN: string;
	GITHUB_REPO: string;
	ACCEPTING_REPORTS?: string;
	CRASH_ISSUES: { get(key: string): Promise<string | null>; put(key: string, value: string): Promise<void> };
	PER_IP_LIMITER: { limit(options: { key: string }): Promise<{ success: boolean }> };
	GLOBAL_LIMITER: { limit(options: { key: string }): Promise<{ success: boolean }> };
}

type Fetch = (input: string, init?: RequestInit) => Promise<Response>;

interface SystemInfo {
	version: string;
	build: string;
	macOS: string;
	mac: string;
	backend?: string;
}

interface CrashSubmission {
	signature: string;
	title: string;
	report: string;
	note?: string;
	occurrences: number;
	system: SystemInfo;
}

interface FeedbackSubmission {
	kind: "problem" | "suggestion";
	title: string;
	details: string;
	/** Where to reply, if they gave an address. */
	contact?: string;
	/** The Lookup it's about, if they chose to include it. */
	lookup?: string;
	system?: SystemInfo;
}

const MAX_BODY = 64 * 1024;

export default {
	// Wrapped: workerd's fetch throws "Illegal invocation" when called as a method of another object.
	fetch: (request: Request, env: Env) => handle(request, env, (input, init) => fetch(input, init)),
};

export async function handle(request: Request, env: Env, fetcher: Fetch): Promise<Response> {
	const { pathname } = new URL(request.url);
	if (request.method === "GET" && pathname === "/") return new Response("Kandong report relay\n");
	const route = pathname === "/v1/crash" ? "crash" : pathname === "/v1/feedback" ? "feedback" : null;
	if (!route) return json({ error: "Not found." }, 404);
	if (request.method !== "POST") return json({ error: "Use POST." }, 405);
	if (env.ACCEPTING_REPORTS === "false") return json({ error: "Kandong isn't accepting reports right now." }, 503);
	if (!request.headers.get("User-Agent")?.startsWith("Kandong/")) return json({ error: "Reports come from Kandong." }, 400);

	const ip = request.headers.get("CF-Connecting-IP") ?? "unknown";
	const [perIP, global] = await Promise.all([env.PER_IP_LIMITER.limit({ key: ip }), env.GLOBAL_LIMITER.limit({ key: "all" })]);
	if (!perIP.success || !global.success) return json({ error: "Too many reports. Try again later." }, 429);

	const text = await request.text();
	if (text.length > MAX_BODY) return json({ error: "The report is too large." }, 413);
	let body: unknown;
	try {
		body = JSON.parse(text);
	} catch {
		return json({ error: "The report isn't valid JSON." }, 400);
	}

	const github = new GitHub(env, fetcher);
	try {
		if (route === "crash") {
			const crash = validCrash(body);
			if (typeof crash === "string") return json({ error: crash }, 400);
			return await fileCrash(crash, env, github);
		}
		const feedback = validFeedback(body);
		if (typeof feedback === "string") return json({ error: feedback }, 400);
		const issue = await github.createIssue(feedback.title, feedbackBody(feedback), feedbackLabels(feedback.kind));
		return json({ issueURL: issue.html_url }, 201);
	} catch (error) {
		console.error("GitHub request failed", error);
		return json({ error: "Couldn't file the report." }, 502);
	}
}

async function fileCrash(crash: CrashSubmission, env: Env, github: GitHub): Promise<Response> {
	const known = await env.CRASH_ISSUES.get(crash.signature);
	if (known) {
		const number = Number(known);
		// The issue may have been deleted or transferred since; then this crash starts a new one.
		if (await github.comment(number, repeatComment(crash))) {
			return json({ issueURL: `https://github.com/${env.GITHUB_REPO}/issues/${number}` }, 200);
		}
	}
	const issue = await github.createIssue(crash.title, crashBody(crash), ["crash", "from-app"]);
	await env.CRASH_ISSUES.put(crash.signature, String(issue.number));
	return json({ issueURL: issue.html_url }, 201);
}

// MARK: Validation

function isObject(value: unknown): value is Record<string, unknown> {
	return typeof value === "object" && value !== null && !Array.isArray(value);
}

function text(value: unknown, max: number, { required = true } = {}): string | undefined | null {
	if (value === undefined || value === null) return required ? null : undefined;
	if (typeof value !== "string") return null;
	const trimmed = value.trim();
	if ((required && trimmed.length === 0) || trimmed.length > max) return null;
	return trimmed;
}

function validSystem(value: unknown): SystemInfo | null {
	if (!isObject(value)) return null;
	const fields = { version: text(value.version, 40), build: text(value.build, 40), macOS: text(value.macOS, 80), mac: text(value.mac, 40) };
	const backend = text(value.backend, 80, { required: false });
	if (Object.values(fields).some((field) => field == null) || backend === null) return null;
	return { ...(fields as Omit<SystemInfo, "backend">), ...(backend ? { backend } : {}) };
}

export function validCrash(value: unknown): CrashSubmission | string {
	if (!isObject(value)) return "Expected a crash report.";
	const signature = typeof value.signature === "string" && /^[0-9a-f]{16}$/.test(value.signature) ? value.signature : null;
	const title = text(value.title, 200);
	const report = text(value.report, 32_000);
	const note = text(value.note, 2_000, { required: false });
	const occurrences = Number.isInteger(value.occurrences) && (value.occurrences as number) >= 1 && (value.occurrences as number) <= 100 ? (value.occurrences as number) : null;
	const system = validSystem(value.system);
	if (!signature || !title || !report || note === null || !occurrences || !system) return "The crash report is incomplete.";
	return { signature, title, report, ...(note ? { note } : {}), occurrences, system };
}

export function validFeedback(value: unknown): FeedbackSubmission | string {
	if (!isObject(value)) return "Expected feedback.";
	const kind = value.kind === "problem" || value.kind === "suggestion" ? value.kind : null;
	const title = text(value.title, 120);
	const details = text(value.details, 8_000, { required: false });
	const contact = text(value.contact, 254, { required: false });
	const lookup = text(value.lookup, 10_000, { required: false });
	const system = value.system === undefined || value.system === null ? undefined : validSystem(value.system);
	if (!kind) return "Choose Problem or Suggestion.";
	if (!title) return "Start with a line of up to 120 characters.";
	if (details === null) return "It can be up to 8,000 characters long.";
	if (contact === null) return "That email address is too long.";
	if (lookup === null) return "The included Lookup is too long.";
	if (system === null) return "The version information is incomplete.";
	return { kind, title, details: details ?? "", ...(contact ? { contact } : {}), ...(lookup ? { lookup } : {}), ...(system ? { system } : {}) };
}

// MARK: Issue text

/** Stops reports from @-mentioning (and so notifying) people. */
export function quiet(text: string): string {
	return text.replace(/@(?=[A-Za-z0-9_-])/g, "@​");
}

/** A code fence longer than any run of backticks inside, so the report can't break out of it. */
export function fenced(text: string, info = "text"): string {
	const longest = Math.max(0, ...(text.match(/`+/g) ?? []).map((run) => run.length));
	const fence = "`".repeat(Math.max(3, longest + 1));
	return `${fence}${info}\n${text}\n${fence}`;
}

function quoted(text: string): string {
	return quiet(text)
		.split("\n")
		.map((line) => `> ${line}`)
		.join("\n");
}

function systemLine(system: SystemInfo): string {
	return [`Kandong ${system.version} (${system.build})`, system.macOS, system.mac, system.backend].filter(Boolean).join(" · ");
}

export function crashBody(crash: CrashSubmission): string {
	const parts = [];
	if (crash.note) parts.push(`**What they were doing:**\n${quoted(crash.note)}`);
	parts.push(
		[
			"| | |",
			"|---|---|",
			`| Kandong | ${crash.system.version} (${crash.system.build}) |`,
			`| macOS | ${crash.system.macOS} |`,
			`| Mac | ${crash.system.mac} |`,
			`| Times since last report | ${crash.occurrences} |`,
		].join("\n"),
	);
	parts.push(fenced(quiet(crash.report)));
	parts.push(`<!-- kandong-crash:${crash.signature} -->\n_Sent from Kandong's crash reporter._`);
	return parts.join("\n\n");
}

export function repeatComment(crash: CrashSubmission): string {
	const times = crash.occurrences === 1 ? "once" : `${crash.occurrences} times`;
	const parts = [`Happened again (${times}) on ${systemLine(crash.system)}.`];
	if (crash.note) parts.push(`**What they were doing:**\n${quoted(crash.note)}`);
	parts.push(`<details><summary>Crash report</summary>\n\n${fenced(quiet(crash.report))}\n\n</details>`);
	return parts.join("\n\n");
}

export function feedbackBody(feedback: FeedbackSubmission): string {
	const parts = [feedback.details ? quiet(feedback.details) : "_No details._"];
	if (feedback.lookup) parts.push(`**The Lookup:**\n${fenced(quiet(feedback.lookup))}`);
	// In code, so GitHub neither links it nor reads it as a mention.
	if (feedback.contact) parts.push(`**Reply to:** \`${feedback.contact.replace(/[`\s]+/g, " ")}\``);
	parts.push(`---\n${feedback.system ? `${systemLine(feedback.system)}\n` : ""}_Sent from Kandong's Send Feedback._`);
	return parts.join("\n\n");
}

export function feedbackLabels(kind: FeedbackSubmission["kind"]): string[] {
	return ["feedback", "from-app", ...(kind === "problem" ? ["bug"] : kind === "suggestion" ? ["enhancement"] : [])];
}

// MARK: GitHub

class GitHub {
	constructor(
		private env: Env,
		private fetcher: Fetch,
	) {}

	private request(path: string, body: unknown): Promise<Response> {
		return this.fetcher(`https://api.github.com/repos/${this.env.GITHUB_REPO}${path}`, {
			method: "POST",
			headers: {
				Accept: "application/vnd.github+json",
				Authorization: `Bearer ${this.env.GITHUB_TOKEN}`,
				"Content-Type": "application/json",
				"User-Agent": "kandong-reports",
				"X-GitHub-Api-Version": "2022-11-28",
			},
			body: JSON.stringify(body),
		});
	}

	async createIssue(title: string, body: string, labels: string[]): Promise<{ number: number; html_url: string }> {
		const response = await this.request("/issues", { title: quiet(title), body, labels });
		if (!response.ok) throw new Error(`Creating an issue failed: ${response.status} ${await response.text()}`);
		return (await response.json()) as { number: number; html_url: string };
	}

	/** False when the issue is gone; throws on other failures. */
	async comment(number: number, body: string): Promise<boolean> {
		const response = await this.request(`/issues/${number}/comments`, { body });
		if (response.status === 404 || response.status === 410) return false;
		if (!response.ok) throw new Error(`Commenting failed: ${response.status} ${await response.text()}`);
		return true;
	}
}

function json(body: unknown, status: number): Response {
	return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
}
