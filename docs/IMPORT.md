[中文](./IMPORT_zh.md) | English

# Import and export

Formats the app reads, what a second import keeps, and what an export writes. A project or folder that remembers its address and syncs later is [Sync from a source](./SOURCE.md). Back to [Features](./FEATURES.md).

## Formats

Paste, pick a file, or fetch an address (the web version fetches through its server, so the address has to be one requests may go to). From the tree header's **+**, or as a new project from the home page.

| Source | What comes in |
| --- | --- |
| CyberAPI | The app's own JSON export, or a **CyberAPI directory** (YAML tree on desktop, `.cyberapi.zip` on web). |
| Postman | A collection. Saved responses become examples. An environment file becomes named environments. Item variables come in. Collection, folder and request `prerequest` scripts import directly; common `test` scripts convert to assertions and extractions, keeping remaining JS statements in Post-response scripts. |
| Insomnia | Requests, folder auth, sub-environments (including environment colors mapped to the palette). `preRequestScript` imports directly, and common `afterResponseScript` assertions/extractions convert while keeping remaining statements in Post-response scripts. |
| Hoppscotch | One collection, an "export all", or an environment, including `preRequestScript` and `testScript`. |
| Thunder Client | A collection (folders, `baseUrl`, auth, form/GraphQL/binary bodies, declarative tests and `set-env-var` extractions) or environment files. Unsupported rules and scripts go to the import report. |
| Yaak | Export JSON (workspaces, folders, HTTP / GraphQL / WebSocket / gRPC requests, shared and named environments including colors, auth). Simple `${[ var ]}`, `${[ uuid.v4() ]}`, `${[ timestamp.unix() ]}` and `${[ timestamp.iso8601() ]}` expressions convert automatically; unrecognized `${[ … ]}` tags and unsupported auth/bodies go to the import report. |
| Apidog | Project JSON exports (`apidogProject` / `apifoxProject`): folders, environments and base URLs, parameter descriptions and schema metadata, request and response schemas, response examples, auth, declarative post-processors, and static conversion of common `customScript` assertions/extractions. Unconverted scripts or rules go to the import report. |
| Bruno | A `.bru` request or environment, or an OpenCollection YAML export. `{{process.env.NAME}}` becomes `{{env(NAME)}}`. Common `tests`, `script:post-response`, `vars:post-response` and `assert` blocks convert to assertions and extractions. |
| Paw / RapidAPI | Paw / RapidAPI JSON exports: nested or parent-linked request groups, headers, query/path params, JSON/form/multipart/GraphQL/binary bodies, Basic/Bearer/API key/Digest/OAuth 2.0/AWS SigV4 auth, and `environmentDomains`. Environment variable, UUID, and timestamp dynamic values convert to CyberAPI templates; unrecognized `com.luckymarmot.*` dynamic values go to the import report. |
| GraphQL SDL | `.graphql` / `.gql` schema files: generates `Queries`, `Mutations` and `Subscriptions` folders of `GraphQL` requests against `{{baseUrl}}/graphql` with bounded selection sets and default variable JSON (and local SDL files can also be loaded straight into the Schema Browser on desktop). |
| Swagger 2 / OpenAPI 3 | JSON or YAML. Security schemes become the project's auth, values left for you. An operation's own scheme is written on that API. `deprecated: true` sets `Deprecated` status, operation `tags` populate custom API tags (keeping the first tag's folder grouping), and the first 2xx JSON response schema becomes an imported schema check. |
| HAR | Calls from a browser's developer tools. Images, scripts and styles a page loads are left out. One folder per host. |
| `.http` | VS Code REST Client and JetBrains HTTP Client (*0.4.1*). Requests parted by `###`. `@name = value` is a variable every environment shares. `http-client.env.json` or `rest-client.environmentVariables` become named environments. `{{$uuid}}`, `{{$timestamp}}`, `{{$randomInt 1 10}}`, `{{$processEnv NAME}}` and the like become this app's template functions. `# @prompt` asks as the request is sent. Response-handler scripts are left behind. `http-client.private.env.json` comes in as plain text, so keep it out of a project the team shares. |
| cURL | A pasted command becomes an API. |

Auth that has a matching kind comes along: Basic, Bearer, JWT Bearer, an API key, Digest, OAuth 2.0 (client credentials, password, authorization code (*0.3.1*), implicit, device code, and `private_key_jwt`), and AWS SigV4 (Postman, Insomnia, Bruno, Thunder Client, Yaak, Apidog, Paw / RapidAPI). A kind the app does not have is left as "inherit".

If the project already signs in, that auth is kept. A named environment that is already there (names compared without case) only gains variables it did not have. Binary / file bodies (`mode: file` in Postman, Insomnia, HAR, Bruno, Thunder Client, Yaak, Apidog, OpenAPI, and `-T` / `--data-binary @` in cURL) import as binary bodies.

A line that is only an address is not a `.http` file. Fetch it instead.

Pre-request scripts from Postman, Bruno (`.bru` and OpenCollection), Insomnia and Hoppscotch import directly into the **Scripts** fields of the API, folder, or project. Common test and post-response scripts in Postman, Bruno, Insomnia, Hoppscotch and Apidog `customScript` — checks on status codes, headers, JSONPath values, body text and response time, as well as variable extractions from response JSON, headers, status or body — convert statically to native assertions and extractions without running JavaScript, while only remaining statements (plus needed variable declarations) stay in `Post-response` scripts so checks do not run twice.

After importing or syncing from a source, the **Import report** only reports script calls the pure-computation sandbox explicitly disallows (`pm.sendRequest`, `bru.sendRequest`, `setNextRequest`, dynamic `require(…)` other than `crypto-js`, `fetch`, `fs`, `process.env`), unrecognized template expressions, unsupported authentication kinds or unsupported request bodies; nothing is shown when everything came through cleanly.

## Where a request matches

Importing into a project counts the APIs already there. Two requests match when the method is the same and the path is the same.

- One leading `{{variable}}`, the scheme and host, the query, the fragment and a trailing slash are dropped before the path is compared.
- `{id}`, `:id` and `{{id}}` are the same placeholder. The rest of the path is case-sensitive.
- gRPC is not matched this way.
- If both addresses name a host in letters and those hosts differ, they are different APIs. A host that is still a variable can match.
- An API the project already has is not added again. When several requests in the file share that path, the first one that changes the API is the one applied.

## Updating what you already have

Importing again offers **Update those** (the default) or **Add only new ones**.

An update follows the import's address, parameters, path parameters and body fields. New ones come in. Ones the import dropped go. What you already set stays:

- A parameter's value, and whether it is switched on.
- The type, required flag, format and enum of a path, query or header parameter. They follow the import, and an empty one clears yours (*0.4.1*).
- A description the import leaves empty, on a parameter or on the API itself. A description the import does write replaces yours.
- The values inside a JSON body, where the field is still the same kind of value. A `{{template}}` may stand in for any value. An array you wrote stays whole. A body that is not plain JSON — comments, or a template where a value would be — stays as you wrote it (*0.4.1*). A non-JSON body of the same type stays. An empty body, or a body of another content type, is the import's.
- Path-parameter values. Your other variables stay, including ones the import does not list.
- The whole auth block, assertions you wrote, examples, extractions and the request's own settings.
- An imported schema check is replaced by the import's, unless you already check the body against a schema of your own. That one stands for it, and the import's schema row is not added.
- The request schema is the import's when the import has one, and yours when it does not.
- The name you gave the API stays.
- Lifecycle `Deprecated` follows the import's `deprecated` flag while local `Developing` / `Released` statuses stay when not deprecated; imported tags merge cleanly alongside tags you added locally.

New APIs go into folders of the same name. An environment variable that already has that name is not added again. An API you have open is rebuilt in the editor. A request the update does not change is not written.

## Directory format (YAML)

Choose **CyberAPI directory…** from a project's Export menu to write a deterministic, version-control-friendly YAML directory tree on the desktop, or download a `.cyberapi.zip` archive in the web version:

- **Layout**: `cyberapi.yaml` at the root (recording format `version`, project ID, settings, environments, shared and per-environment variables, and root `order`), a subdirectory with `_folder.yaml` per folder (settings, folder variables, child `order`), and `<slug>.yaml` per API. Filenames are human-readable slugs; alignment and tree ordering follow the recorded ULIDs and `order` arrays.
- **What is kept or omitted**: saves shared scripts (`shared_script`), shared JSON schemas (`settings.schemas` inside `cyberapi.yaml`), lifecycle `status`, custom `tags`, scripts, assertions, extractions, schemas, examples, environment colors, and production flags with `\n` line endings and literal `|` block scalars for multiline bodies/descriptions/scripts; secret variable values are omitted (names and `secret: true` flags are kept), and OAuth tokens and response history are not written.
- **Re-importing by ID (with diff preview)**: pick **Choose directory…** (desktop; picking `cyberapi.yaml` or a `.zip` also opens directory preview) or **Choose zip…** (web) in the Import dialog — or choose **Import from mirror repository…** on a server project whose bridge has Git mirroring enabled to pull the project's latest committed subdirectory directly from the mirror remote. Instead of method+path merging, CyberAPI previews all additions, removals, renames, moves, environment/variable updates, and line-by-line API request diffs first:
  - **Same project ID**: aligns by item ID and replaces the project whole on confirm. Local projects support 10-second undo; server projects replace the local working copy and mark it unsynced while leaving device-only `LocalItems` untouched.
  - **Different project ID (or importing as a new project)**: regenerates all IDs as a copy before replacing or creating the project.
  - Files with a `version` newer than this build supports are rejected with an upgrade message.

## Adding only what is new

Choose this when the file should not touch APIs the project already has. Matching APIs stay as they are. The rest are added, into folders of the same name.

## Export

Export an API, a folder or a project as CyberAPI's own JSON file, or export a whole project as a **CyberAPI directory…** (folder tree on desktop, `.cyberapi.zip` on web; CyberAPI JSON and YAML directory exports preserve shared scripts, auth, environment variables, environment colors and production flags cleanly on re-import, with secret values masked).

A folder or a project can also be a Postman collection (v2.1, including collection, folder and item pre-request/test scripts, though shared scripts stay omitted from Postman and all other external formats), OpenAPI 3 YAML, a HAR 1.2 archive (`.har`), an HTTP file (`.http`), a standalone HTML documentation file (`.html`), or standalone Markdown documentation (`.md`):

- OpenAPI: the variable in front of the address becomes `servers`; `Deprecated` APIs emit `deprecated: true`, custom `tags` emit directly as operation `tags` (falling back to the parent folder name when empty); project shared JSON schemas emit under `components.schemas` (and import back cleanly from `components.schemas` / Swagger 2 `definitions`); bodies are examples with a schema read off them; auth is the kind only (values are not written; OAuth 2.0 writes the flow, the token URL and the scopes; authorization code also writes the authorization URL and the loopback callback, *0.3.1*); gRPC and WebSocket calls are left out.
- HAR 1.2 (`.har`): resolves active non-secret environment prefixes on addresses, merges global and folder headers with static auth (`Basic`, `Bearer`, `API Key`), writes the first example as a response when present, keeps secret values empty, and leaves out gRPC and WebSocket calls.
- HTTP file (`.http`): writes shared and active non-secret variables as `@name = value`, merges global and folder headers with static auth, preserves descriptions, `# @no-redirect`, HTTP/2, GraphQL and WebSocket requests, and leaves out gRPC calls. Secret variable values are never written.
- Markdown documentation (`.md`): renders GitHub-Flavored Markdown with a table of contents, Base URL table, inherited parameters and auth, request/response schemas, saved examples, and cURL / grpcurl snippets while keeping all secrets masked (also available per-API via **Copy Markdown** in the Docs tab).

## Copy as code

Any request can be copied as code. The menu groups the command line, scripting languages and compiled languages. cURL is first.

cURL, HTTPie, wget, JavaScript `fetch`, Node.js axios, Python `requests`, PHP Guzzle, Ruby `Net::HTTP`, Dart `http`, PowerShell, Go `net/http`, Rust reqwest, Java `HttpClient`, Kotlin OkHttp, C# `HttpClient`, Swift `URLSession`.

cURL is one option a line, as Postman and Insomnia write it: `--request`, `--url`, `--header`s, then `--data` (a JSON body indented by 4 spaces), `--data-binary` or `--form`, each line ending in `\`; it pastes back in as an API.

Following redirects and checking certificates follow the settings. Current session runtime variables and templates (including shared script template functions) are evaluated without executing pre-request scripts. Digest is written in the library's own way where that library answers it. OAuth 2.0 writes the token you have now, or one line saying where to get one. gRPC is grpcurl. WebSocket is websocat.
