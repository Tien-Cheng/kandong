# Coding agent Backends are driven through ACP subprocesses

Optional Backends for subscription-backed coding agents — Antigravity (`agy`), Cursor (`agent` / `cursor-agent`), Grok Build (`grok`), and an "Other ACP agent" escape hatch — are driven by launching the user's own unmodified CLI as a local **Agent Client Protocol (ACP)** server over JSON-RPC on stdio. Unlike ChatGPT ([ADR 0008](0008-direct-chatgpt-plan-sign-in.md)), none of these services offers a public consumer OAuth API, and extracting their local tokens violates vendor terms; driving the unmodified CLI through its official ACP entrypoint avoids holding or touching any credentials while keeping a single protocol across all of them.

ACP Backends are user-added from **Add Backend** (which scans common macOS CLI paths so installed binaries are surfaced and pre-filled, without silently adding rows or changing the Default backend). Each Backend lazily starts one warm subprocess, runs every Lookup in a fresh ACP session so requests never bleed context, and shuts the subprocess down after an idle period or on settings change, removal, or app quit. Each subprocess starts in its own private empty directory. Kandong offers no filesystem or terminal capabilities, passes no MCP servers, and rejects permission and tool requests. These measures only constrain operations routed through Kandong.

Screen content is untrusted, so Kandong requests a best-effort tool lockdown before each prompt: it asks for Ask mode and then `tools: none` whenever the server advertises those options (re-reading the option list each change returns, since selecting Ask can add or remove options), and passes Antigravity [session-only settings](https://antigravity.google/docs/settings/?tab=cli) before `acp` to [deny file, command, URL and MCP operations](https://antigravity.google/docs/permissions/?tab=cli) without editing account settings. Stock Antigravity, Cursor and Grok Build do not advertise a `tools: none` ACP selector, so missing session options do not block Lookups, and Kandong may proceed when the CLI declines or ignores a requested restriction. Because there is no OS sandbox and a subprocess runs with the user's privileges, the UI tells users to only configure trusted CLIs.

Because these CLIs call cloud models (and Kandong cannot verify that a custom subprocess stays offline), every ACP Backend is treated as cloud (`isOnDevice == false`) and can never be selected as the Local backend (⇧).

## Considered Options

- **One-shot headless CLI (`-p`) per Lookup**: Simpler lifecycle and `agy -p` accepts `--json-schema`, but pays CLI cold-start latency on every Lookup, Passage, Reverse reading pass, and Explain, requires separate flag and stream parsers per vendor, and makes tool isolation inconsistent.
- **Direct HTTP APIs using extracted local CLI credentials**: Eliminates subprocesses, but violates vendor Terms of Service (including Antigravity Section 6) and breaks whenever CLI auth formats change.
- **Curated Claude Code preset via third-party ACP adapter**: `claude` has no native `acp` subcommand (it requires a separate npm adapter), Anthropic's subscription policy is stricter toward third-party apps, and Kandong already has a native Claude API Backend; users who install `claude-agent-acp` can still configure it via *Other ACP agent*.

## Consequences

- ACP has no universal `response_format: json_schema` or standard `system` prompt field, so structured Lookup replies rely on uniform inline prompt framing and Kandong's existing JSON extraction (`Prompts.decode` and `PartialJSON`).
- Model lists, per-task Thinking (`thought_level`, defaulting to `low` for translating and model default for explaining), and image capability (`promptCapabilities.image` with `VisionSupport` and on-device OCR fallback) come from each server's ACP handshake and `configOptions`, so behaviour still depends on upstream CLI versions and policy stability.
