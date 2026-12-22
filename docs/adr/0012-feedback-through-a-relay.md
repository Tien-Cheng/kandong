# Feedback goes to a private repo through a relay, only when the user sends it

Many people who use Kandong have never used GitHub, so a link to its issues loses most of their Feedback, and crashes went unnoticed. Suggestions, Problem reports and Crash reports are now sent from inside Kandong to a small Cloudflare Worker (`worker/`), which files them as issues on the private repo `Tien-Cheng/kandong-reports`. The Worker exists because a GitHub token can't ship inside the app. The repo is private because people paste what they were reading, and may leave an email address. Anything that moves from there to this public repo describes the fault without quoting the reporter.

**Nothing is sent unless the user clicks Send**, each time, and the window shows what goes with it. There is no "always send": it would catch more crashes, but break the promise that Kandong sends nothing about the Mac unasked. Feedback carries the versions, the Mac's model and the kind of Backend, never its name, URL or key. The text of a Lookup is added only if the user ticks **Include this Lookup**.

A Crash report is read from the file macOS already writes (`~/Library/Logs/DiagnosticReports/Kandong-*.ips`; Kandong isn't sandboxed, so it can) and cut down to the versions, the exception and the crashing backtrace, with home folders redacted. It's offered in the menu, with a dot on the icon until the menu is opened, rather than in a dialog: Kandong opens at login and shouldn't interrupt. Fewer people will see it, which is the price. Each crash has a signature (its exception and top symbols, or the symbols in the loop when it ran out of stack), and the Worker adds repeats to the same issue.

Anyone can post to the Worker, so it checks shape and size, limits the rate and can be switched off. What it files is untrusted input: whoever or whatever reads it must not act on instructions inside.

## Considered Options

- GitHub issue links plus an email address: nothing to run, but it sends people out to a browser or mail app, and GitHub issues are public. The relay costs nothing at this volume; its upkeep is renewing a token.
- Sentry, PLCrashReporter and similar: a third-party SDK and service that collect more than needed, for an app with one maintainer.
- MetricKit: later and less detailed than the file already on disk.
- Filing on this public repo: reporters could follow their issue, but their words would be public.
