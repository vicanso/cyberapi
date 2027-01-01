[中文](./CHECKS_zh.md) | English

# Checks, docs and runs

How an API says what it returns, how a response is checked, and how a folder or a project is run. Back to [Features](./FEATURES.md).

## Docs

- The Docs tab is Markdown, with a switch between editing and preview.
- It lists input and output fields: path parameters, query, headers and form or multipart rows, plus nested fields taken from the request JSON Schema and from a response JSON Schema assertion. Each field shows its type, whether it is required, and its description.
- Path, query and header rows also show the type, required flag, format and enum recorded from OpenAPI or Swagger (*0.4.1*). A row that never recorded them leaves those blank, and blank is not optional. Form and file rows do not show them. The four cannot be edited.
- **Request schema…** and **Response schema…** in that tab write a schema, infer one from the current JSON body or response, or pick **Reference shared schema…** to insert `{"$ref": "#/components/schemas/<Name>"}` pointing at project-level components managed in **Shared schemas…**.
- The JSON body toolbar has **Sample**, which fills a body from the request schema. When the body does not conform, the toolbar and the moment before send say so. Sending is not blocked.
- **Keep as example** in the history menu saves the response on screen. Open it in Docs to read, select or copy the body.
- A folder's description is in the folder's settings.
- Descriptions, schemas and examples go with the project: teammates see them, an assistant reads them through MCP, and Postman and OpenAPI exports carry them (the description, the request and response schemas, saved responses and response examples). They come in from Postman (saved responses included), Insomnia and OpenAPI.
- A server project also has a read-only page at `GET /v1/docs/<project-id>` (**Online documentation** in the project menu; on the web, also in the project card's menu, including for a viewer. Desktop project cards do not have it). Open it with a session or `?token=cat_…`. **Public preview** in the home page's Edit project dialog publishes that one project: the page can then be opened with no session and no token, and secret values stay masked. Turning it off makes it private again. Saving it waits with the project's other unsynced changes, and the page follows after the next sync. A new server project can be published in the same dialog as it is created. A browser that opens a private address while signed out is sent to the sign-in page and, after signing in, back to the document. The token in a link still opens the document directly, and it is not copied onto the sign-in address. It renders the folder tree, descriptions, field tables (with shared `$ref`s resolved inline), a **Data Models** section when shared schemas exist, examples and code snippets in several languages, with secrets masked. The parameter table adds Type, Required, Format and Enum (*0.4.1*). Required is `required` or `optional` when it was recorded, and blank when it was not. A column that is empty for every parameter of that API is left out. When every path starts with the same `{{variable}}`, the page and the code samples write it as `BASE_URL`, and each environment's address is listed under the project description. Two different variables keep their names.
- On that page each sidebar folder collapses, shows how many APIs it holds, and stays hidden while a filter matches nothing inside it. Collapse and Expand apply to every folder. `/` or Ctrl/Cmd-K focuses the filter; Escape clears it. Copy path copies the path, Copy URL adds the selected base, and the code sample and the `#` beside the title can be copied too. When every path shares one `{{variable}}` and an environment stores a real address for it, the switcher at the top replaces `BASE_URL` in the samples. An empty optional query parameter is left out of those samples; a required one stays even with an empty value, and the parameter table still lists both. A schema table longer than 25 fields starts with the first 20. The response is `private, no-cache` and carries an ETag of the project revision, so an unchanged project can answer `304`.

## Assertions

No script required. In the Assert tab each row checks one thing against the response on screen, and updates as you edit it.

- The subject is the status, a header, a value a JSONPath finds, the body, the time or the size.
- The check is equals, contains, matches a pattern, exists, greater or less than, or is of a type.
- A failure writes what was found. The status line combines declarative assertions and `pm.test` script checks; a click there opens Assert. Both declarative assertions and script test results are also listed together in Assert and in Run records.
- An assistant that sends the API is told the same in that answer. The history keeps script logs and script test outcomes per response, while declarative assertions re-evaluate as you edit them.

## Scripts and console

Write pre-request and post-response JavaScript in an API's **Scripts** tab, in **Folder settings…**, and in **Project auth & scripts…**.

- **Pure-computation sandbox.** Scripts run in an embedded Boa JavaScript engine with `pm.*`, `bru.*`, `CryptoJS` (including `require('crypto-js')`), `URL` / `URLSearchParams`, `atob`/`btoa`, Chai `expect`, and `console.{log,info,warn,error,debug}` — with no network (`pm.sendRequest`, `fetch`), timer (`setTimeout`), or filesystem access, and no `setNextRequest`.
- **Execution order.** On every send, pre-request scripts run `Project → Outer folder → Inner folder → API` before template substitution and auth signing so scripts can modify the draft request (`pm.request`) or session runtime variables (`pm.environment.set`, `pm.collectionVariables.set`, `pm.variables.set`, `bru.setEnvVar`, `bru.setVar`) for templates and signing. If any pre-request layer throws, hits runtime limits, or exceeds the 1,000 ms timeout, sending aborts before hitting the network, rolls back runtime changes from that attempt, preserves pre-failure console logs, and displays an inline error card with scope and line/column.
- **Post-response order.** After response arrivals and declarative **Extract** rules complete, post-response scripts run `Project → … → API` before declarative assertions. An error inside one post-response layer records a failed script test for that layer while preserving response display, history, already-recorded tests, and remaining layers/assertions.
- **Console and secret masking.** Every `console.*` line and error message is masked against the project's secret values before hitting state or history, and appears in the response **Console** tab with severity level, scope tag, `+Nms` timing, level filter, Copy All, and Clear.
- **Shared scripts.** Projects and folders can each define an ES module shared script (`export function …`; external `import` is blocked in the same pure-computation Boa sandbox). Innermost folder exports override outer folders and the project; in `{{fn(…)}}` templates, built-in template functions keep priority (flagged with an editor warning), parameters are passed as strings, and non-string return values are JSON-serialized. Exported functions work anywhere templates or scripts run — manual sends, **Copy as code** (template calls only), **Run…**, **Load test…**, **Monitors…**, MCP, and `cyberapi-cli`.

## JSON Schema

A row can check that the body's JSON conforms to a JSON Schema (*0.4.1*).

- Write it in the dialog's editor, or pick **Reference shared schema…** to point at a project component under `#/components/schemas/<Name>` (or `#/definitions/<Name>`). The default draft is 2020-12. A `$schema` picks another. Valid schemas in **Shared schemas…** resolve locally; nothing is fetched over the network.
- Where it does not conform, the first 3 places are listed.
- Importing OpenAPI or Swagger makes the schema of each operation's first 2xx JSON response such a row, marked as the import's. [Sync from a source](./SOURCE.md) replaces those imported rows with the document's. A check you wrote yourself stays beside it. Editing the imported row makes it yours: the next sync keeps that edit and brings the document's row back as well. Importing again by hand is different: your own schema check stands for the imported one, so the import's row is not added. See [Import](./IMPORT.md).
- Exporting OpenAPI writes this row as the response schema, in the OpenAPI 3.0 shape: `nullable`, exclusive bounds as flags, its own `$defs` written in. What 3.0 does not have, such as `if`, is left out.
- `cyberapi-cli run` checks it too, so a contract test can live in CI.

## Examples as checks

A row can require the answer to match one example kept on the API: the status and the body.

- JSON is compared by value. Spacing and key order do not matter. The row can list JSONPaths to ignore (a timestamp, an id). Those places are dropped from both sides before the comparison.
- Text is compared as written. Ignore paths do not apply to it.
- The example is the one saved on the API. Editing it changes the next check.

## Runs

**Run…** on a folder or a project sends its APIs one after another, in the tree's order — or run a saved **Run plan** with a custom sequence and skip conditions.

- **Run plans.** Switch **Target** in the runner dialog to save reusable **Run plans** in project settings: pick any subset of APIs in custom order (including repeating an API), enable or disable steps, set per-step execution defaults (`delay`, `retries`, `bail`), and attach a declarative **Step condition** (`Always`, `Previous passed`, `Variable exists`, `Variable missing / empty`, `Variable equals`, `Variable not equals`) evaluated against pass data rows, session runtime variables, API/folder variables, and the selected named environment. For example, run `Login` only when `token` is missing so later passes reuse the extracted token. Viewers can inspect saved plans or customize steps locally for a single run without modifying project settings.
- Set a delay between sends, how many times to retry a failure, and whether to stop at the first failure.
- Each send shows its answer and how its assertions held. Steps whose condition is not met (or whose API was removed) are marked **Skipped**: they do not send requests, wait for inter-step delays, write API history, or trigger **Stop on failure**. The dialog tallies passed, failed, and skipped steps; JUnit XML emits `<skipped message="…"/>` and HTML reports render skipped rows separately. With no assertions, an error status is a failure.
- Export the result as JUnit XML or a self-contained HTML report. Pick a send afterwards to open that API there.
- Give data — a CSV with a header row (a leading UTF-8 BOM is ignored), a JSON array of objects, or one JSON object — pasted, or picked on the desktop. The APIs run once for each row, and once for that one object. A column is `{{value(column)}}`.
- Under the assertions, **Extract** (and `pm.*.set` / `bru.set*` in scripts) writes values into a per-project session runtime layer so subsequent manual sends or requests later in a run can read them as `{{value(name)}}`, `{{name}}`, or an address's `{{name}}`. Log in once (manually or in a run), then send the token.
- Session runtime values are persisted locally per reader per project (encrypted with the local master key on desktop, stored per-account on the server) without modifying shared environments, bumping project revision, syncing, or entering backups; view, toggle sensitive reveal, remove rows, or clear them in the Variables dialog. If another API references a variable that can only come from an extraction and has no value yet, a prompt below the address bar lets you send that producer API in one click. What was sent is kept in each API's history, as any send is.
- In an environment marked as production, the run asks once before it starts.
- Manual runs save into **Run records…** (newest 20 per account/project; local projects keep them in the local database, server projects keep them on the server) without storing response bodies, with secret values masked and failure actuals truncated to 1 KB. Scheduled monitor runs also save into **Run records…** (newest 50 per monitor by default, filterable by monitor). Open **Run records…** from the finished runner dialog, the project menu, the Monitors dialog, or the command palette (`⌘/Ctrl-K`) to inspect assertion failures, export JUnit XML / HTML reports, or click **Compare with previous** to list newly failed, newly passed, and notably slower/faster APIs. `cyberapi-cli run` stays stateless and does not write run records.

## Monitors

Server projects have **Monitors…** (in the project menu and command palette on the web and in signed-in desktop builds) to run a folder or the whole project on a schedule on `cyberapi-bridge` (*0.7.1*).

- **Schedule and run options.** Each monitor picks a target (a folder, a saved **Run plan**, or the entire project), an optional named environment, a 5-field UTC cron expression (plus shortcuts such as `@hourly` / `@daily`), inter-request delay, retry count, and stop-on-failure. The shortest allowed cron gap is enforced by the server (`--monitor-min-interval`, 300 seconds / 5 minutes by default).
- **Monitor credentials and OAuth.** Monitors never read any member's personal secret values or OAuth tokens. When the selected scope references secret variables, an editor or manager can fill in dedicated **Monitor credentials** right in the monitor form; once saved, existing values cannot be read back in clear text and are encrypted at rest on the server (`--monitor-key-file` — without it, credential inputs stay disabled, though monitors with no secrets still run). Client Credentials and Password Grant OAuth flows acquire tokens automatically using monitor credentials; APIs using browser-interactive OAuth (Authorization Code + PKCE or Implicit) are recorded as **Skipped** with the reason explained. Each scheduled run starts with an isolated session runtime variable layer for extractions and discards it when finished.
- **Run records and state-change alerts.** Every run saves into **Run records…** (`--monitor-keep-runs`, 50 per monitor by default) without response bodies and with secrets masked. Notifications fire only when health changes (passing → failing, or failing → recovered) over configured project **Notification channels** (generic Webhook, Feishu, DingTalk, WeCom, Slack — also shared with server project sync change notifications), reporting failed APIs, failing assertions, and — when `--public-url` is configured — a deep link to that run record. Monitor sends and webhook requests follow the bridge's [where requests may go](./DEPLOY.md#where-requests-may-go) target rules and global `--max-sends` concurrency limit.
- **Permissions and scope.** Viewers can inspect monitors and their run records; editors and managers can create, edit, enable/disable, delete, trigger manual runs, and manage notification channels. Monitors, monitor credentials, and notification channels live on the server only — they do not bump project revision and are excluded from working copies, YAML directory exports, Git mirrors, backups, and MCP.

## The command line

`cyberapi-cli run` is the same run without the window. How to install it, and `--env`, `--env-file`, `--var`, `--data` and `--prompt`, is in [Installing](./INSTALL.md#the-command-line).

```sh
cyberapi-cli run project.json --env staging --data users.csv --junit results.xml
cyberapi-cli run project.json --plan "Smoke Flow" --env staging --bail=false
cyberapi-cli run --server https://cyberapi.example.com --token "$CYBERAPI_TOKEN" --project "Shop API" --plan "Smoke Flow" --secret API_KEY=… --junit results.xml
```

- **Local projects:** pass a positional `<FILE>` — CyberAPI's own JSON export, a CyberAPI YAML directory (or its `cyberapi.yaml` / `.cyberapi.zip`), or anything the app imports. When running a directory, relative `file://` paths resolve against that directory root.
- **Server projects:** omit `<FILE>` and pass `--server <URL>` (or `CYBERAPI_SERVER`, preserving any reverse-proxy sub-path such as `https://host/cyberapi`), `--token <TOKEN>` (or `CYBERAPI_TOKEN`, an account's `cat_…` MCP token), and `--project <ID_OR_NAME>` (exact ULID ID or unique case-insensitive project name). Combining `<FILE>` with `--server` / `--token` / `--project` is rejected with exit code `2`. The CLI fetches a read-only snapshot from `POST <server>/v1/cli/project` (honoring `--insecure` and `--resolve`, and preserving all server ULIDs so `--plan` and `{{g(api_id, …)}}` work identically) and runs requests directly from the runner host.
- **Secret variables (`--secret` and `CYBERAPI_SECRET_*`):** for every variable listed in `secret_variables`, the CLI resolves its runtime value by variable name in priority order: `--secret NAME=VALUE` (repeatable), exact `CYBERAPI_SECRET_<NAME>`, then normalized `CYBERAPI_SECRET_<UPPER_ALNUM_OR_UNDERSCORE>` (ASCII alphanumeric uppercased, all other characters replaced with `_`). Secret injection works for both server projects and local project files; resolved secrets and `--token` are never printed or logged, and secret values are masked (`••••`) across stdout, JUnit XML, and HTML reports.
- `--folder` runs one folder in tree order; `--plan <NAME_OR_ID>` (mutually exclusive with `--folder`) runs a saved **Run plan** matched by ULID ID or case-insensitive name, honoring custom step order and skip conditions and falling back to the plan's `delay_ms`, `retries`, and `bail` unless overridden via `--delay-ms`, `--retries`, or `--bail=false`.
- Each send is printed as it ends (`- … skipped: …` for skipped steps). `--delay-ms`, `--retries` and `--bail` match the dialog. `--junit` writes JUnit XML (including `<skipped/>` tags). `--html` writes an HTML report. `--resolve HOST:PORT:IP` (repeatable, supporting IPv4, `[::1]` / `::1`, `*.domain`, and `*`) overrides DNS resolution directly on that run, taking precedence over the project's configured host mappings.
- Skipped steps do not fail the run; the exit code is non-zero when any executed step fails (exit code `2` on invalid arguments or setup/fetch errors).

## Load test

On the desktop, open **Load test…** from the address bar gauge icon next to **Send**, an API's context menu, an open tab's menu, the **Run…** dialog (**Load test this plan…** when a **Run plan** is selected), or the command palette (`⌘/Ctrl-K`) to load-test either that single API or any saved **Run plan** (*0.4.1*).

- 1 to 200 senders at once (values above 50 display a non-blocking warning about local file descriptors/ephemeral ports and target server load). Run for a number of sends (up to 100,000) or a duration (up to 10 minutes), with an optional linear **Ramp-up** duration (0–600 seconds; `0` starts all senders immediately).
- Choose **Target** to switch between the active API and any saved **Run plan** in the project. In scenario mode, each virtual worker runs enabled steps sequentially per iteration using an isolated copy of session runtime values — honoring `StepCondition` skip rules, declarative extractions, and pre/post scripts without ever writing to API history, persisted runtime variables, or cookies.
- Optional **Assertions** sampling (`None`, `1%`, `10%`, `100%`) evaluates declarative assertions on sampled responses (skipping JSON parsing when unneeded). No answer, an HTTP/gRPC error status, or a failed sampled assertion counts as a failure, and **Assertion pass rate** appears when assertions are checked.
- As it goes: sends per second, error rate, mean, fastest and slowest, P50 / P90 / P95 / P99, a live latency distribution histogram and RPS / P95 trend chart, and outcome counts.
- Export raw samples as RFC 4180 **CSV** (with formula-injection protection) or export summary reports as **JSON** or a self-contained **HTML** report with SVG charts.
- Variables, cookies and tokens are read once at the start. When pre-request scripts exist on the API or its ancestors, each virtual send executes pre-request scripts against a read-only clone of initial session runtime values (never writing back to storage). `{{uuid()}}`, `{{random(…)}}`, `{{randomString(…)}}`, `{{cnName()}}`, `{{cnPhone()}}`, `{{cnIdCard()}}`, `{{now(…)}}`, `{{timestamp()}}` and `{{$random*}}` draw a new value on every send.
- Redirects are not followed. A Digest challenge is not answered. Nothing is written to the history, and cookies the answers set are not kept.
- In an environment marked as production, it asks first.
- The web version has none of this. Its sends go through the server, and an account may have only so many at once.
