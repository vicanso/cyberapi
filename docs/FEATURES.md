[中文](./FEATURES_zh.md) | English

# Cyber API features

What the desktop app and the web version do. Where only one of them does something, it says so. Back to the [README](../README.md).

Longer guides: [checks and runs](./CHECKS.md), [import and export](./IMPORT.md), [sync from a source](./SOURCE.md). Pictures of the desktop app: [gallery](./GALLERY.md).

A version in italics is in nightly builds until that release.

## Native and fast

- macOS, Windows and Linux, drawn on the GPU with GPUI. A project with thousands of APIs opens at once.
- Light and dark themes, English and Chinese, adjustable text size and line wrapping, and customizable UI and editor fonts on the desktop.
- The desktop window reopens where you left it, on each screen.
- On the desktop, the title bar shows when it is checking for updates and displays a new-version badge when one is ready. Clicking the badge opens a release-notes popover with **Skip this version** and **Update & Restart**; updating closes the popover and shows download progress inline in the title bar.
- **About** (from the menu or settings) shows the version, Git commit, build time, rendering engine and platform architecture.

## Projects, folders and APIs

- Search by name or pinyin. Drag to reorder, duplicate, move into a folder, or copy an API's config.
- Find and replace across a project or a folder — URIs, query parameters, headers and bodies. Preview the matches, then replace. Undo from the notice for 10 seconds.
- Pin the APIs you use most (⌘/Ctrl-1…9). Pins sit in the title bar and are not repeated in the tab bar. Opening a pin selects that API in the tree.
- Each unpinned API you open stays as a tab across the request and the response, up to 16, ordered by frecency with the first 5 kept in stable positions so frequent and new requests stay on screen without shifting your top tabs. Edits, responses and a request still on its way are there when you come back. Close one with its inline button, a middle click or ⌘/Ctrl-W (the others, those to the right, or all from its menu). Ctrl-Tab / Ctrl-Shift-Tab switches without reordering. The tabs are open again next time. Hide that bar under Editor in the settings (*0.3.1*); the pins stay.
- On the desktop, **Open in a new window** (*0.4.1*) puts that API's request and response side by side, with its own environment switcher, so you can send against another environment without changing the main window. Its tab stays and says where it went. Closing the window (or ⌘W) brings it back. Closing the tab or leaving the project closes the window.
- **New scratch request** (project menu or command palette) opens a tab on this project's variables and environment. It stays in your own settings across a restart and is dropped when you close the tab. **Save to project…** picks a folder and it becomes an API there (*0.3.1*).
- Group projects on the home page.
- Copy or move an API or a folder to another project — the project, then the folder. The whole request and a folder's settings go along. The response history does not. Variables the other project lacks are named afterwards (*0.4.1*).
- Undo a delete from its notice within 10 seconds. It comes back where it was, with what it held and its pins. Its APIs' response history does not (*0.4.1*).
- ⌘/Ctrl-Enter sends, ⌘/Ctrl-N adds an API, ⌘/Ctrl-F finds one, ⌘/Ctrl-L goes to the address. Arrow keys walk the tree. Delete and ⌘/Ctrl-D delete and duplicate. A list shows every shortcut.
- ⌘/Ctrl-K opens the command palette on any page: find an API in any project (name, path, folder, method, pinyin), open a project, switch the environment, or run a command (new API, import, run, load test, recent responses, global history, settings).
- In the web version, opening a project or selecting an API updates the browser URL (`#project=…` / `#project=…&api=…`) so links can be copied and shared directly (*0.9.2*).

## Requests

- Query, headers and a body: JSON, form, multipart, binary / file, XML or plain text. **Format** on a JSON body also formats JSONL (one JSON value per line), normalizes relaxed JSON (unquoted keys, single quotes, trailing commas and comments) into standard JSON, and indents incomplete JSON best-effort while keeping `{{…}}` templates (*0.9.2*). A query typed into the address moves to the Query table by default, or turn on **Edit query parameters in URL** under Editor in the settings to keep and edit the query string directly in the address bar without the standalone Query table (saved in the same compatible format). Any key-value list can be edited in bulk as text. Press ⌘/Ctrl-/ in a parameter row to toggle it on or off, or in bulk text and request bodies to toggle line comments. Hover a `{{...}}` variable in the address bar, parameter values, or request body to preview its resolved value and source layer (secrets stay masked).
- Path parameters appear above Query when the address has `:param` or `{param}` (and `{{variable}}` or `{{template}}` expressions can also be placed directly in the URL path). They are filled in as the request goes out and as code is generated, and they travel with OpenAPI `in: path` parameters and Postman URL variables.
- Each row of path parameters, query, headers, form bodies and folder variables can carry a description (*0.4.1*). Bulk edit keeps it. OpenAPI, Postman, Apidog and Insomnia bring it in. Postman, OpenAPI and MCP take it out. What a later import or a source sync does with an empty description is in [Import](./IMPORT.md) and [Sync from a source](./SOURCE.md).
- OpenAPI, Swagger and Apidog keep the type, required flag, format and enum of each path, query and header parameter (*0.4.1*). The Docs tab and the online page show them, and the `*` on each parameter row marks or toggles whether it is required. An empty cell was never recorded. What a later import or a source sync does with the four is in [Import](./IMPORT.md) and [Sync from a source](./SOURCE.md).
- Auth on the API, or inherited from its folder or the project: Basic, a bearer token, JWT Bearer (signed right before sending with HS256/384/512, RS256/384/512, PS256/384/512, ES256/384 or EdDSA, JSON header/payload with templates and secret variables, in `Authorization` or query), an API key in a header or the query, Digest, OAuth 2.0 (client credentials, password, or device authorization grant with user code + polling on both desktop and web), or AWS SigV4 (signed right before sending with optional session token and S3 `X-Amz-Content-Sha256`). Values can be template functions. An audience and a resource go along when the server asks. The token is kept as cookies are — yours, never in the project, its sync or a backup — and is asked for again when it expires or the API answers 401, the refresh token first. The client signs in with a Basic header, in the body, or with `private_key_jwt` (signed JWT assertion with RS/PS/ES/EdDSA PEM key and optional `kid`).
- On the desktop, OAuth 2.0 can also be the authorization code with PKCE (*0.3.1*) or implicit (`response_type=token`, reading `access_token` from the callback `#fragment`). **Authorize** opens the system browser and listens on `127.0.0.1`, on a random port unless you set one. The web version can save that setup and says the browser step is desktop-only. A run, the command line and an assistant do not open a browser or poll headlessly; without a saved or refresh token, they say to authorize first.
- A folder's headers go out with every API in it.
- Timeouts, HTTP/1.1 or HTTP/2, whether to follow redirects, and whether to accept a self-signed certificate. An API can override any of these in its own Settings tab.
- On the desktop, requests can go through an HTTP or SOCKS5 proxy: manual settings take precedence, then `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY` environment variables, then the OS system proxy and PAC script on macOS and Windows (toggleable in settings; Linux reads manual settings and environment variables only). Client certificates (PEM, or PKCS#12 with a password) are presented to the hosts they are for, and extra CAs — a company's own — can be trusted.
- Binary / file and multipart bodies on the desktop: pick a local file (stored as a `file://` path), with the `Content-Type` of a binary body guessed from the extension by default and editable; an imported `file://` field with no path asks for one as you send, and Copy as Code writes `--data-binary @path` or its library equivalent. In the web version picked files stay in the page's memory: what syncs is a `webfile://` marker, and the bytes are not sent along to other clients.
- The web version sends from its server, and only to public addresses (*0.3.1*). A private address is refused, and the failure says why.

## GraphQL

- The query, the variables and the operation name are edited apart, with highlighting. POST sends JSON. GET sends query parameters.
- **Format** indents the query (comments kept) and the variables.
- The response's `errors` are shown above the body and marked in the query where they point.
- Fetch the endpoint's schema (or load a local `.graphql` / `.gql` SDL file on the desktop) and the editor completes fields, arguments and enum values. Browse the schema and click a field to put it in the query.
- A subscription sent over HTTP shows results as they arrive when the server answers with an event stream (GraphQL Yoga, graphql-sse).
- An address of `ws://` or `wss://` subscribes with graphql-transport-ws. **Subscribe** opens it. Each `next` or `error` shows as it comes, and the conversation is kept in the history when it ends. Desktop only, as WebSocket is. An HTTP subscription is unchanged.
- GraphQL requests from Postman, Insomnia, Hoppscotch, Thunder Client, Yaak, Apidog and Bruno stay GraphQL.

## gRPC

- Unary calls and server streams. Pick gRPC, give `host:port`, and choose the method from server reflection or, on the desktop, from `.proto` files.
- The message is JSON (start from an example; template functions work). Metadata are headers. The reply is JSON, with the call's status.
- A server stream shows each reply as it arrives, with its time, until it ends or you stop it.
- The API keeps the definitions that service needs, so it can be sent anywhere, including the web version, without asking the server again. Copy a call as grpcurl.
- Client streams and bidirectional streams connect on the desktop. **Connect** opens the call. **Send message** sends the editor's message, templates run each time. **Finish sending** closes a client stream and the one reply comes after. A bidirectional stream sends and receives together. The conversation is kept when it ends.
- The web version can edit those methods. A run, the command line and an assistant skip them.

## WebSocket

- Method WS, address `ws://` or `wss://` (`http(s)://` is taken as the matching WebSocket). **Connect** uses the API's query, headers, cookies and auth, including an OAuth 2.0 token, through the proxy and with that host's client certificate.
- **Send message** (or ⌘/Ctrl-Enter) sends the Message tab. Templates run on each send. Messages show as they go, each with its time. Binary messages are base64.
- **Disconnect**, or the server closing, keeps the conversation in the history. A refused upgrade is shown as an ordinary response.
- A conversation is kept up to 64 MB, as a response body is. Past that the connection closes and the history says it was cut. A streaming gRPC call and a GraphQL subscription are the same (*0.4.1*).
- Copy as websocat. Desktop only: the web server does not relay WebSockets, and a run, the command line and an assistant skip them.

## Server-sent events

An event stream (`text/event-stream`) shows as it arrives: time, type, id and data. Pick one to read it whole, including the retry it asked for. Stop when you want, or when the server ends it. What arrived is kept, as events or as the raw body. Streams from OpenAI (Chat Completions & Responses API), Anthropic, Gemini and Ollama are automatically aggregated into an AI view with live Markdown, collapsible thinking, tool calls, TTFT, tok/s, token usage and one-click copy, with an instant toggle back to the raw Events list.

## Variables and functions

- Environment variables, custom variables and global headers, shared by every environment or set per named environment (dev, staging, prod). Switch beside the project's name. The choice is yours, not the team's. Named environments can each carry an explicit palette color (red, orange, yellow, green, blue, purple or gray) shown as a dot in environment menus and as a tinted switcher pill in the workspace and detached window.
- The variables dialog can show one layer, or a **matrix** across Shared and every environment: missing cells are highlighted, and duplicate names can be folded into one.
- An editor can mark an environment as production (*0.4.1*). Without a custom color, the switcher turns red (a chosen custom color is kept). A request that may change something — anything but GET, HEAD, OPTIONS and a GraphQL query, including gRPC and WebSocket — asks first. You can skip the question for that project until the app quits. Running a folder or the project asks once. An assistant sends only what would not be asked about.
- A folder can have variables of its own (*0.4.1*), read as `{{value(name)}}` or `{{name}}` (both read custom and environment variables across URLs, parameters, headers, auth, and bodies). The nearest wins: a run's data and session runtime values (written by extractions and scripts), the API's path parameters, the inner folder, outer folders, the environment, then the shared variables; referencing a variable of the same name falls through to lower layers. Templates inside a variable's value are evaluated too. Keep a value that changes with the environment in the environment.
- Extractions configured under Assert and `pm.*.set` / `bru.set*` calls in scripts write into that per-project session runtime layer, persisted locally per reader (AES-256-GCM encrypted on desktop, isolated per account on the server, never modifying environments, syncing, or entering backups). View, reveal sensitive values, remove individual entries, or clear them in the Variables dialog. When a request references an extracted variable with no value yet, a banner below the address bar identifies the producing API and lets you send it first with one click. When a request references undefined `{{variable}}` templates (with no extraction producer), a warning bar below the address bar lists them with a quick shortcut to **Variables…**, and sending shows a non-blocking warning without blocking the request.
- The lock on a row makes that variable secret. The project keeps the name. The value is yours: never synced, exported or backed up, and each teammate, viewers included, fills in their own. On the desktop, local secret values, OAuth tokens, client certificate passwords and server session tokens are encrypted at rest with a per-machine master key (stored in macOS Keychain / Windows Credential Manager in release builds, or a `0600` key file on Linux / dev). It is masked on screen and in the request the history keeps. An assistant sees the name.
- Hints while you type (typing `{{` completes both environment and custom variable names directly), and hovering over a `{{variable}}`, `{{value(name)}}`, `:param` or URL environment prefix previews the resolved value and its multi-layer precedence chain (`Runtime` / `Extracted` → `API` → `Folder` → `Environment` → `Shared`) with secret values kept masked across every shadowed layer. `{{g(api, data.token)}}` reads a field of another API's latest response. Also `{{value(name)}}` (or `{{name}}`), `{{timestamp()}}`, `{{now(%Y-%m-%d)}}`, `{{uuid()}}`, `{{random(1, 100)}}`, `{{randomString(16)}}`, `{{cnName()}}`, `{{cnPhone()}}`, `{{cnIdCard()}}`, `{{md5(…)}}`, `{{sha256(…)}}`, `{{hmacSha256(key, data)}}`, `{{urlEncode(…)}}`, and Postman's `{{$uuid}}` / `{{$guid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}` and the full `{{$random*}}` dynamic variables (such as `{{$randomEmail}}`, `{{$randomFullName}}`, `{{$randomIP}}`, …).
- From *0.4.1*: `{{now(%Y-%m-%d, -1d)}}` (shift by s / m / h / d / w), `{{sha1(…)}}`, `{{sha512(…)}}`, `{{hmacSha1(…)}}`, `{{hmacSha512(…)}}`, `{{base64Decode(…)}}`, `{{urlDecode(…)}}`, `{{base64.readFile(…)}}`, `{{readTextFile(…)}}`, `{{openFile()}}` (pick a file as you send), `{{prompt(label)}}` (asked as you send, such as a one-time code, remembered until the app quits), `{{env(NAME)}}` (this machine's environment, including what the shell's startup files export; desktop).
- `{{op("op://vault/item/field")}}` reads secrets on demand from 1Password CLI (`op read --no-newline`, desktop and `cyberapi-cli` only; cached in session RAM only, automatically masked as `••••` in sent history, Details, socket/stream logs, and script console output, and never resolved or embedded in Copy as code, browser, bridge, or MCP).
- **Shared scripts** on a project (**Project auth & scripts…**) or folder (**Folder settings…**): `export`ed JavaScript module functions work both as `{{fn(…)}}` template functions (arguments are passed as strings, non-string return values are serialized as JSON, nearest folder wins over outer folders and the project, built-in template functions take priority on name collisions with an editor warning, and exported functions appear in `{{` completion hints) and as global helpers in pre-request and post-response scripts across manual sends, **Copy as code**, **Run…**, **Load test…**, **Monitors…**, MCP, and `cyberapi-cli`.

## Responses

- Time split into DNS, TCP, TLS, the server and transfer.
- The request as it went out. Each header says where it came from. Secrets stay masked until you show them. Headers, cookies and the sent headers can be filtered and copied per row or as a table. The whole exchange can be read as `curl -v` prints it.
- JSON opens indented (Pretty) by default, or switch to Raw or a tree (remembered; NDJSON too). A node's menu copies the value, the JSON or a JSONPath, copies `{{g(api, path)}}`, or adds a JSONPath assertion or an extraction.
- Images in place, fitted or zoomed, with format and size. A PDF in the system viewer. HTML in the browser, on the desktop. Other bytes as hex. A body with no content type is recognized from its first bytes.
- Copy a body or save it. Search the body or the wire text from the status bar or ⌘/Ctrl-F, with match case and next / previous. Narrow JSON with a JSONPath kept per API.
- A history per API, 5 to 100 entries (10 by default), set under Data. Each entry shows the method and path. Picking one puts that request back in the editor. Compare two responses line by line; JSON is indented first, and unchanged parts fold.
- **Console** in the response panel shows secret-masked `console.log`/`info`/`warn`/`error`/`debug` output from pre-request and post-response scripts with source layer tags and level filtering; pre-request script failures abort sending cleanly and display an inline error card with line/column details and pre-failure console logs.
- **Recent responses** on the project lists the newest 50 across its APIs. Pick one to open that API there. **Global history…** (from the home page toolbar, project menu, or ⌘/Ctrl-K) merges recent responses across all visible projects with instant keyword, project, method, status group (`2xx`/`3xx`/`4xx`/`5xx`/`Error`), and latency filters, and jumps straight to that API and response.
- A large body stays quick. The panel shows the first 1–2 MiB of a text body and of the wire view, 1 by default, set under Data (*0.3.1*). A line too long to wrap scrolls sideways. On the desktop, HTTP responses over 64 MB stream directly to a temporary file on disk instead of truncating in memory, with **Save**, **Open**, and **Reveal in folder** actions.

## Docs, checks and runs

An API's Docs tab says what it is for, lists its fields — path, query and header parameters include type, required, format and enum (*0.4.1*) — keeps example responses, and lets you **Copy Markdown** (including `Base URL` and masked secrets, ready to paste into an LLM) from the Docs tab, API/folder/project menus, tab strip, response toolbar, and command palette. A server project's online page is that same view in the browser (responsive on narrow screens, with **Copy Markdown** buttons on every API, folder, and project header as well as raw Markdown via `/v1/docs/{project}?format=md` or `Accept: text/markdown`), and any project or folder can also be exported as a standalone `.html` or `.md` documentation file on desktop and web. It stays private until **Public preview** is turned on in **Edit** on the home page: anyone with the address can then read it without signing in, and secret values stay masked. Turning it off makes the page private again. The change waits with the project's other unsynced edits and takes effect on the next sync. A new server project can be published in that same dialog as it is created. Otherwise, opening it while signed out goes to sign-in and then back to the page. Assertions check the answer as you edit them. **Run…** sends a folder or the project in order, **Run records…** keeps the latest runs without response bodies so you can inspect failures, compare against the previous run, or export JUnit XML / HTML reports, **Monitors…** schedules recurring UTC cron checks on server projects with encrypted monitor credentials and Webhook / Feishu / DingTalk / WeCom / Slack alerts when status changes, and `cyberapi-cli run` runs projects or YAML directories in a terminal or CI. The desktop app can also load-test one API with live latency/throughput charts and JSON or HTML report export.

[Checks, docs and runs](./CHECKS.md) — fields and schemas, assertions, examples, runs, scheduled monitors, running projects/directories from the command line, load tests.

## Cookies

Saved from each response and sent with the requests they match, shared across every project by default, or isolated to the current project from **Cookies**. Search, add, edit, delete or clear them (toggling isolation off returns to the shared jar while keeping this project's cookies intact).

## Import, export and code

Paste a cURL command to make an API, or copy any request as cURL, HTTPie, wget, JavaScript `fetch`, Node axios, Python `requests`, PHP Guzzle, Ruby `Net::HTTP`, Dart `http`, PowerShell, Go `net/http`, Rust reqwest, Java or C# `HttpClient`, Kotlin OkHttp, or Swift `URLSession`.

- Import Postman, Insomnia, Hoppscotch, Thunder Client, Yaak, Apidog, Bruno, Paw / RapidAPI, GraphQL SDL (`.graphql` / `.gql`), Swagger 2 / OpenAPI 3, HAR, `.http` files and cURL. Postman, Bruno, Insomnia, Hoppscotch and Apidog pre-request scripts import directly into the **Scripts** tab (`Project → Folder → API`), and common test / post-response scripts convert statically to native assertions and extractions with only remaining statements kept in **Post-response** scripts. Importing again updates matching APIs by default and keeps the values you typed, and an import report lists only unsupported script APIs (such as `pm.sendRequest` or `setNextRequest`), unrecognized templates, Paw dynamic values, or unsupported auth and bodies. Export projects or folders as CyberAPI JSON, a deterministic CyberAPI YAML directory (`.cyberapi.zip` on the web; both carry shared scripts, whereas external formats such as Postman do not) with diff-preview ID-aligned re-import, Postman Collection v2.1 (including pre-request and test scripts), OpenAPI 3 YAML, HAR 1.2, `.http`, or standalone HTML / Markdown documentation. Copy as code evaluates current session runtime variables and templates (including shared script template functions) without running pre-request scripts. A project or folder can remember the address it came from and sync later.

[Import and export](./IMPORT.md) — formats, what an update keeps, export. [Sync from a source](./SOURCE.md) — a bound document, including server-side and device-local scheduled sync that follows the document and leaves your values and secrets.

## Mock server

- On the desktop, **Mock server…** answers on this machine from the project's examples or response JSON Schemas (port 4010 unless you choose another, with configurable simulated latency).
- A server project also has `/v1/mock/<project-id>/…` on the bridge, shown in that dialog. Call it with a session or an MCP token (`Authorization: Bearer cat_…`, `X-CyberAPI-Token`, or `?token=cat_…`).
- The method and the path pick the API. The path is the address without its variable, scheme and host. `{{id}}`, `:id` and `{id}` match any one segment, and more fixed segments win. Examples can include `[key=value]`, `[header:k=v]` or `[body:a.b=v]` conditions in their name, or be picked via `x-mock-example` (`_mock_example`). When an API has no example — or with `x-mock-dynamic: true` / `x-mock-example: @schema` — CyberAPI generates realistic JSON from its response JSON Schema with built-in Faker data. `x-mock-status` (`_mock_status`) overrides the HTTP status, and `x-mock-delay` (`_mock_delay`) simulates latency (up to 10 s locally, 5 s on the bridge). Neither an example nor a response schema returns a 404 explaining why.
- Any origin may call it. It follows the project as you edit. The desktop dialog lists what the local server answered.

## Your data

On the desktop, back up and restore in the same format as the earlier Tauri app. The app also backs up once a day into `backups` in the data folder and keeps the newest 7. Turn that off, or open the folder, under Local data (*0.4.1*).

## Teams

- One binary or one Docker image, at the root or under a sub-path. Accounts come from invitations. Roles on a project are viewer, editor and manager. Share a project with accounts or teams, or move it to another team.
- Project managers can enable **Only managers can delete synced APIs and folders** in **Project auth & scripts…** so editors keep full editing access (including deleting their own scratch tabs and local-only items) without deleting or moving away synced project items.
- The desktop app signs in to the same server. The home page lists the team's projects as they appear. Upload a local project and keep its history. Edit a shared project offline and sync when you choose. If someone else changed it meanwhile, disjoint edits auto-merge item by item (APIs, folders, variables, environments, settings, and sibling order), and any conflicting items open a side-by-side diff resolver where you choose per item before syncing. On the web, keeping yours sends the APIs you changed and leaves the ones you never opened.
- An API or a folder can stay local and out of that sync.
- Shared server projects show subtle live teammate avatar/initial pills in the API tree and open tabs (excluding local-only and scratch items, with no revision bumps or database storage).
- Synced server APIs include a **Comments** tab where project members can post comments and `@username` mentions with autocomplete, without changing project revisions or exports; unread `@mentions` appear in a title-bar bell popover that jumps straight to the commented API.
- The server keeps the last 50 versions of a project, taken before each sync. An editor restores one from **Versions…**. The copy that was replaced is kept too, so a restore can be undone.
- Compare a version with now, or with the version after it (*0.4.1*): folders and APIs added, removed, renamed, moved or edited, and variables and environments that changed. Open an edited API to see where its request differs.
- When configured on the server (*0.7.1*), projects are mirrored one-way to a Git repository in YAML directory format without ever affecting sync; failed pushes mark revisions as **Mirror not pushed** in **Versions…** and catch up automatically, and editors can pull the latest mirrored commit back through ID-aligned diff preview via **Import from mirror repository…**.
- A system administrator sees a live **Deployment self-check** dialog on first sign-in (and anytime from the Settings menu) verifying the database, `--allow-target` ranges, OIDC, Git mirror push reachability, AI endpoint, and scheduled monitor scheduler, with direct links to deployment docs.
- Project **Notification channels** (*0.7.1*, shared with scheduled monitors) send a summary when a server project syncs changes (who synced, plus added / removed / modified / moved counts, without secret or variable values) and a deep link to compare that version over Webhook, Feishu, DingTalk, WeCom, or Slack.
- When the server is set up for OpenID Connect (*0.4.1*), the sign-in page and the desktop offer single sign-on. An invited account whose name is that person's email is linked on the first sign-in. The password still works.

## AI assistants

The web server, and the desktop app on `127.0.0.1`, are MCP servers. Claude Code, Cursor and other MCP clients sign in with a token and read projects, APIs, variables and responses, with secrets masked.

- Allowed to send: it may send saved APIs (running pre-request and post-response scripts and updating the caller's session runtime variables). If the API has assertions or `pm.test` checks, that reply lists each result, console logs, and, where one failed, what was found (with secrets masked). Those results are not kept in the history (*0.3.1*).
- Allowed to change: it may create and edit APIs where you can edit. It cannot delete. On the desktop, local projects go through the local server. A server project goes through the server's MCP endpoint.
- **Contextual AI actions** (opt-in and hidden until configured): generate assertions from a response, write or refine pre-request / post-response / shared JS scripts in natural language, explain failed sends or HTTP/gRPC/pre-request errors, and generate sample JSON request bodies from schema or description. Every call displays a masked outgoing prompt preview first (secrets replaced with `••••` / `***`, response bodies capped at 32 KB on a UTF-8 boundary) and writes nothing until you confirm. Configure an OpenAI-compatible provider on the desktop under **Settings → AI** (API key encrypted locally in `ai.json`, outside the database, sync, and backups), or configure `--ai-*` on `cyberapi-bridge` (web uses the server proxy; when local AI is unset on desktop, signed-in server projects reuse that server's AI while purely local projects never send context to a server).
