# Local engine protocol v1

The runtime schemas in `shared/protocol.ts` are authoritative. Electron starts a trusted, fixed executable with no arguments, no shell and private stdin/stdout pipes. The child runs without elevation. Do not open a localhost port. Use UTF-8, one JSON object per line, and flush each response. Stdout carries protocol messages only. The client discards stderr. Redact URLs, query strings, credentials and full paths in diagnostic messages.

## Request and reply

Electron sends a string request ID, a version and the command fields at the top level. It opens with getStatus. All successful commands return a **full** snapshot. Asynchronous changes use the same schema with an event envelope. Example handshake with no capabilities yet:

```json
{"v":1,"id":"1","op":"getStatus"}
{"v":1,"id":"1","result":{"active":false,"adapters":[],"jobs":[],"rules":[],"caps":[],"started":1797790000000,"history":[],"test":null}}
```

The envelope `id` is always the request ID. Commands with their own `id` field (setAdapter, controlDownload) carry that value as `target` on the wire, for example `{"v":1,"id":"3","op":"setAdapter","target":"cf3cb188-…","enabled":false}`. Earlier shells spread the command after the request ID, so the adapter or job ID overwrote the request ID and the reply could never be matched. Engines accept `target`, and fall back to `id` when `target` is missing. The TypeScript `Command` type is unchanged.

A request like `{"v":1,"id":"2","op":"startBoost"}` can return `{"v":1,"id":"2","error":"No usable adapters"}`. Publish `{"v":1,"event":"status","data":SNAPSHOT}` where SNAPSHOT stands for the full JSON object, on changes and about once a second during transfers. Keep responses in state order. Return a running or queued state within 10 seconds for long work. Invalid messages, protocol mismatches, timeout and process exits take the engine offline. On stdin EOF stop and restore temporary changes immediately. The shell can terminate a remaining child after 2.5 seconds. Also implement independent recovery for abrupt termination.

## Commands and state

- getStatus, getCapabilities and getAdapters return current state. The UI derives enabled controls from caps. Advertise only supported features.
- boost enables startBoost and stopBoost. The active flag means balancing is enabled. It is not proof of speedup.
- adapters enables setAdapter with id and optional enabled. limits enables its limit field in decimal Mbps. Zero means unlimited. Use stable IDs and the wired and mobile roles. Keep unavailable lines visible with connected false, zero throughput and nullable latency in milliseconds.
- downloads enables addDownload with url and folder, and controlDownload with id and action (pause, resume, cancel, retry). Report non-controllable observations with controllable false. Never fabricate third-party job metadata.
- rules enables setAppRule with rule containing name, path and route, plus optional remove. Path can be a built-in executable name or absolute Windows path. Routes are Automatic, Ethernet only, 5G only and System default. Live rules persist in the engine, independently of demo rules.
- speedTest enables runSpeedTest. Set test.running immediately. Publish wired, mobile and both measurements in Mbps and the completion time in at. Use null before the first test.
- simulate is reserved for the in-process demo. Never expose it from a real engine.

Optional extension (backward compatible): each adapter may include `budget` (bytes, 0 = none), `budgetPeriod` (`"day"` or `"month"`) and `used` (bytes counted in the current period). `setAdapter` accepts `budget` and `budgetPeriod`. A line over its budget stays visible but is not used. The UI shows the budget row only when the engine reports these fields.

Optional extension (backward compatible): a snapshot may include `systemProxy: {enabled, applied, blocked?}`, and the shell may send `{"op":"setSystemProxy","enabled":true|false}`.

- **Meaning:** whether the user opted in to routing Steam download hosts through the per-user Windows proxy while boost is on. `applied` says it is in effect right now. `blocked` explains why it could not be applied, for example an existing proxy.
- **Older shells:** zod drops the unknown field, so they keep working.
- **Engines without it:** they omit the field, and the UI hides the toggle.

Optional extensions in 0.2 (all backward compatible; older shells drop unknown fields, older engines omit them):

- `features`: names of supported extensions, currently `goals`, `backup`, `ledger` and `lineCheck`. They are not in `caps`, because older shells reject a snapshot with an unknown capability name. Shells must ignore names they do not know.
- Adapter `backup` (use only when no other line works) and `speed` (measured Mbps, absent until measured), `proven` (two long transfers confirmed it; until then show a range), `wifi` (Wi-Fi that is not known to be a phone, but could be), `phone` (only on Wi-Fi lines: it counts as a phone), `online` (false when a connected line lost its internet access) and `preferred` (Windows sends internet traffic over it). `setAdapter` accepts `backup`, and `phone` for Wi-Fi lines.
- `addDownload` accepts `goal` (`"fastest"`, `"deadline"` or `"ethernet"`, default `"fastest"`) and `deadline` (Unix milliseconds, required with `"deadline"`).
- Jobs added by the user report `goal`, `deadline`, `late` (the deadline was missed, or will be at the current speed) and, once completed, `receipt: {secs, saved?, wired, mobile, unsure, verified}`. `unsure` means part of it used Wi-Fi or a route Windows chose, so `mobile` may not be all the phone data. `saved` is an estimate against the measured Ethernet speed. Application transfers have none of these.
- `{"op":"previewDownload","ref":"…","url":"…"}` asks for a file's size. The answer appears as `preview: {ref, running, size?, ranged, error?}`. It carries the caller's `ref`, never the link. A new request replaces the previous one, and `{"op":"cancelPreview"}` withdraws it. With `goal: "ethernet"` the question itself uses Ethernet only; otherwise a phone is asked only when there is no Ethernet.
- `ledger: {day, month}`, each `{total, downloads, tests, apps: [{name, bytes}], other}`: mobile data in bytes.
- `{"op":"runLineCheck"}` starts a line check, reported as `lineCheck: {running, at, findings: [{ok, title, detail}]}`. Findings never contain addresses.

- `test.note`: why a speed test value is missing or may be too low, for example because the server refused one line.

The real engine, how it implements each capability, and its limits are described in [backend.md](backend.md).

Use decimal Mbps for every rate, bytes for sizes and counters, and Unix epoch milliseconds for started and at. Return up to 901 chronological one-second samples including the current sample. The UI sums the wired and mobile values. Report only relevant download throughput, without double counting virtual interfaces. Surface degraded operation through the optional warning field. Use the same job status strings and exact casing as the TypeScript schemas.
