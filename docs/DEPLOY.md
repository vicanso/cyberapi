[中文](./DEPLOY_zh.md) | English

# Deploying the web version

The web version is one program, `cyberapi-bridge`. It serves the page (the app compiled to WebAssembly, built into the binary) and its API from one address, keeps the accounts, teams, projects, response history, cookies and settings in PostgreSQL or MySQL, and sends the requests the page prepares. It keeps nothing on its own disk.

This guide follows `main`. What a release does not have yet is marked with the version it comes in (*0.2.2*), and is in the `nightly` builds until then; a release's own guide is at its tag, `https://github.com/vicanso/cyberapi/blob/v<version>/docs/DEPLOY.md`.

- [What you need](#what-you-need)
- [Try it](#try-it)
- [Docker Compose](#docker-compose)
- [The binary, with systemd](#the-binary-with-systemd)
- [Kubernetes (Helm)](#kubernetes-helm)
- [Options](#options)
- [The first administrator](#the-first-administrator)
- [HTTPS behind a reverse proxy](#https-behind-a-reverse-proxy)
- [Where requests may go](#where-requests-may-go)
- [Accounts, teams and invitations](#accounts-teams-and-invitations)
- [Signing in from the desktop app](#signing-in-from-the-desktop-app)
- [AI assistants (MCP)](#ai-assistants-mcp)
- [Upgrading](#upgrading)
- [Backups](#backups)
- [Git mirror](#git-mirror)

## What you need

- **A database**: PostgreSQL or MySQL (CI tests PostgreSQL 18 and MySQL 8.4). Give the bridge an empty database and a user that can create tables in it: it creates the schema on its first start and brings it up to date on every start after.
- **The program**: the image [`vicanso/cyberapi-web`](https://hub.docker.com/r/vicanso/cyberapi-web) for linux/amd64 and linux/arm64 (tags: each version such as `0.10.0`, `latest`, and `nightly` from `main`), or `cyberapi-web-<version>-x86_64-unknown-linux-gnu.tar.gz` from [Releases](https://github.com/vicanso/cyberapi/releases) (glibc 2.28 or newer from *0.7.1* — Debian 10+, Ubuntu 20.04+, RHEL/AlmaLinux/Rocky 8+; earlier releases needed glibc 2.39).
- **HTTPS** in front of it for anything beyond a try on your own machine: the login cookie is `Secure`, which browsers send over HTTPS only.

## Try it

On your own machine, against a PostgreSQL you already have:

```bash
docker run --rm -p 127.0.0.1:7380:7380 \
  -e CYBERAPI_BRIDGE_STORE=postgres://user:password@host.docker.internal:5432/cyberapi \
  vicanso/cyberapi-web --insecure-cookie
```

`host.docker.internal` is the host as Docker Desktop names it; on Linux add `--add-host=host.docker.internal:host-gateway`. Open http://127.0.0.1:7380/ and make the first administrator with the setup token from the log ([below](#the-first-administrator)). Arguments after the image name go to the bridge; `--insecure-cookie` lets the login work over plain HTTP, for trying it only.

## Docker Compose

The bridge and a PostgreSQL beside it, published on this host's loopback for a reverse proxy on the same host:

```yaml
# compose.yaml
services:
  db:
    image: postgres:18
    environment:
      POSTGRES_USER: cyberapi
      POSTGRES_PASSWORD: change-me
      POSTGRES_DB: cyberapi
    volumes:
      - db:/var/lib/postgresql
    healthcheck:
      test: ["CMD", "pg_isready", "-U", "cyberapi"]
      interval: 5s
      retries: 20
    restart: unless-stopped

  cyberapi:
    image: vicanso/cyberapi-web:0.10.0
    environment:
      CYBERAPI_BRIDGE_STORE: postgres://cyberapi:change-me@db:5432/cyberapi
    ports:
      - "127.0.0.1:7380:7380"
    depends_on:
      db:
        condition: service_healthy
    restart: unless-stopped

volumes:
  db:
```

```bash
docker compose up -d
docker compose logs cyberapi | grep setup_token
```

Pin a version as above rather than `latest`, so an upgrade is a decision ([Upgrading](#upgrading)). With MySQL the address is `mysql://user:password@host:3306/cyberapi`.

The image runs as a non-root user on a distroless base (no shell), listens on `0.0.0.0:7380` inside the container, and stops cleanly on `docker stop`: requests under way finish first.

## The binary, with systemd

```bash
tar -xzf cyberapi-web-0.10.0-x86_64-unknown-linux-gnu.tar.gz
sudo install -m 755 cyberapi-web-0.10.0-x86_64-unknown-linux-gnu/cyberapi-bridge /usr/local/bin/
```

The database address goes in a file only root can read, not on the command line, where anyone who can list processes would see it:

```bash
# /etc/cyberapi/bridge.env  (chmod 600)
CYBERAPI_BRIDGE_STORE=postgres://cyberapi:change-me@127.0.0.1:5432/cyberapi
```

```ini
# /etc/systemd/system/cyberapi-bridge.service
[Unit]
Description=Cyber API web version
After=network-online.target
Wants=network-online.target

[Service]
EnvironmentFile=/etc/cyberapi/bridge.env
Environment=CYBERAPI_BRIDGE_LISTEN=127.0.0.1:7380
ExecStart=/usr/local/bin/cyberapi-bridge
DynamicUser=yes
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now cyberapi-bridge
journalctl -u cyberapi-bridge | grep setup_token
```

## Kubernetes (Helm)

*0.3.1.* A chart is in the repository, `deploy/helm/cyberapi`: one Deployment of the image, a Service and, if you want one, an Ingress. It does not make the database: give it one you have.

```bash
git clone https://github.com/vicanso/cyberapi && cd cyberapi
kubectl create secret generic cyberapi-db \
  --from-literal=store-url='postgres://cyberapi:change-me@postgres:5432/cyberapi'
helm install cyberapi deploy/helm/cyberapi \
  --set store.existingSecret=cyberapi-db \
  --set ingress.enabled=true --set 'ingress.hosts[0].host=cyberapi.example.com' \
  --set 'ingress.hosts[0].paths[0].path=/' --set 'ingress.hosts[0].paths[0].pathType=Prefix'
```

- **The database**: `store.existingSecret` (and `store.existingSecretKey`, `store-url` by default) names a Secret of yours; or `store.url` puts the URL in a Secret the chart writes. Without either it refuses to install.
- **The first administrator**: `setupToken.value` or `setupToken.existingSecret`; without one the token is in the log (`kubectl logs deploy/cyberapi | grep -i "setup token"`).
- **The options** above, as values: `bridge.basePath` (the ingress path should match it), `bridge.allowTargets` (a list), `bridge.publicOnly` (on by default; requests go to public addresses only), `bridge.maxSends` (*0.4.1*; empty: the bridge's default), `bridge.insecureCookie`, `bridge.oidc` (*0.4.1*; issuer, client id, client secret and an optional redirect URL), `bridge.gitMirror` (*0.7.1*; one-way Git mirror options, mounting `/tmp` automatically and accepting `sshKeySecret` / `sshKnownHostsConfigMap`), `bridge.publicUrl` (*0.7.1*; external base URL for notification links), `bridge.monitors` (*0.7.1*; monitor key Secret mount, minimum interval, and run record retention), `bridge.ai` (`endpoint`, `model`, `apiKey` / `existingSecret`, `rateLimit`), and `bridge.extraArgs` / `bridge.extraEnv` for the rest.
- **One replica** (`replicaCount: 1`): the login throttle, the MCP limit and the requests under way at once are counted in each process. When `bridge.gitMirror.url` is enabled across multiple replicas, a database advisory lock elects one pusher at a time; scheduled monitor execution across multiple replicas likewise elects one scheduler leader via database advisory lock. The pod runs as non-root with a read-only root filesystem; it is ready once it reaches its database.
- **TLS** is the Ingress's (`ingress.tls`): behind it the login cookie stays `Secure`. A version other than the chart's is `image.tag` (`nightly` follows `main`).

## Options

Each is a flag and, where given, an environment variable.

| Flag | Environment variable | |
|---|---|---|
| `--store <url>` | `CYBERAPI_BRIDGE_STORE` | **Required.** `postgres://…` or `mysql://…`. Prefer the variable: it is not shown in the process list, and the password is left out of the bridge's error messages. |
| `--listen <addr>` | `CYBERAPI_BRIDGE_LISTEN` | Where to listen. `127.0.0.1:7380` by default; the image sets `0.0.0.0:7380`. |
| `--setup-token <token>` | `CYBERAPI_BRIDGE_SETUP_TOKEN` | The token the first administrator is made with. Random, and logged, when not given. |
| `--allow-target <ranges>` | `CYBERAPI_BRIDGE_ALLOW_TARGETS` | Address ranges requests may also go to, comma-separated, e.g. `127.0.0.1/32` ([Where requests may go](#where-requests-may-go)). |
| `--public-only` | `CYBERAPI_BRIDGE_PUBLIC_ONLY` | *0.2.2*, and what the bridge does without it since *0.3.1*. Requests go to public addresses only either way; a private range is `--allow-target`. |
| `--base-path <path>` | `CYBERAPI_BRIDGE_BASE_PATH` | *0.2.2.* Serve the page and the API under this path, e.g. `/cyberapi`, and keep the login cookie to it ([under a sub-path](#https-behind-a-reverse-proxy)). Empty by default: the root. |
| `--max-sends <n>` | `CYBERAPI_BRIDGE_MAX_SENDS` | *0.4.1.* How many requests of all accounts may be under way at once, `64` by default; one more is answered "busy" at once. Each may hold up to 64 MB of response and its answer to the page, so this bounds the bridge's memory. |
| `--oidc-issuer <url>` | `CYBERAPI_BRIDGE_OIDC_ISSUER` | *0.4.1.* The OpenID Connect issuer. With the client id and secret, the sign-in page and the desktop offer single sign-on. Blank is unset. |
| `--oidc-client-id <id>` | `CYBERAPI_BRIDGE_OIDC_CLIENT_ID` | *0.4.1.* The client id the provider gave this bridge. |
| `--oidc-client-secret <secret>` | `CYBERAPI_BRIDGE_OIDC_CLIENT_SECRET` | *0.4.1.* The client secret. Prefer the variable. |
| `--oidc-redirect <url>` | `CYBERAPI_BRIDGE_OIDC_REDIRECT` | *0.4.1.* The full callback URL. Set it behind a reverse proxy; otherwise the bridge builds `{base}/v1/oidc/callback` from the request. |
| `--git-mirror-url <url>` | `CYBERAPI_BRIDGE_GIT_MIRROR_URL` | *0.7.1.* Remote Git repository URL for one-way project mirroring ([Git mirror](#git-mirror)). Blank is unset. Exempt from `--allow-target` (private/intranet Git servers allowed). |
| `--git-mirror-branch <name>` | `CYBERAPI_BRIDGE_GIT_MIRROR_BRANCH` | *0.7.1.* Target branch in the mirror repository, `main` by default. |
| `--git-mirror-token <token>` | `CYBERAPI_BRIDGE_GIT_MIRROR_TOKEN` | *0.7.1.* HTTPS token or password for the mirror remote (put any username in the URL if needed; otherwise `x-access-token` is used). Prefer the variable. |
| `--git-mirror-ssh-key <path>` | `CYBERAPI_BRIDGE_GIT_MIRROR_SSH_KEY` | *0.7.1.* SSH private key file for `ssh://` or `git@…` mirror URLs (mutually exclusive with `--git-mirror-token`). |
| `--git-mirror-ssh-known-hosts <path>` | `CYBERAPI_BRIDGE_GIT_MIRROR_SSH_KNOWN_HOSTS` | *0.7.1.* OpenSSH `known_hosts` file used to verify SSH server host keys. |
| `--git-mirror-committer-name <name>` | `CYBERAPI_BRIDGE_GIT_MIRROR_COMMITTER_NAME` | *0.7.1.* Git committer name for mirror commits, `CyberAPI` by default. |
| `--git-mirror-committer-email <email>` | `CYBERAPI_BRIDGE_GIT_MIRROR_COMMITTER_EMAIL` | *0.7.1.* Git committer email for mirror commits, `cyberapi@localhost` by default. |
| `--git-mirror-allow <list>` | `CYBERAPI_BRIDGE_GIT_MIRROR_ALLOW` | *0.7.1.* Optional comma-separated list of project IDs, team IDs, team names or `personal-<username>` spaces to mirror. Empty mirrors every project. |
| `--git-mirror-cache-dir <dir>` | `CYBERAPI_BRIDGE_GIT_MIRROR_CACHE_DIR` | *0.7.1.* Local scratch directory holding bare cache repositories (defaults to a temporary directory). |
| `--monitor-key-file <path>` | `CYBERAPI_BRIDGE_MONITOR_KEY_FILE` | *0.7.1.* Path to a 32-byte master key file (raw bytes, 64 hex chars, or base64) used to encrypt [scheduled monitor](./CHECKS.md#monitors) credentials on the server. |
| `--monitor-min-interval <secs>` | `CYBERAPI_BRIDGE_MONITOR_MIN_INTERVAL` | *0.7.1.* Shortest allowed cron interval for scheduled monitors in seconds, `300` (5 minutes) by default. |
| `--monitor-keep-runs <n>` | `CYBERAPI_BRIDGE_MONITOR_KEEP_RUNS` | *0.7.1.* Number of recent run records retained per scheduled monitor, `50` by default. |
| `--public-url <url>` | `CYBERAPI_BRIDGE_PUBLIC_URL` | *0.7.1.* External browser base URL included as a deep link in monitor and change notifications. |
| `--ai-endpoint <url>` | `CYBERAPI_BRIDGE_AI_ENDPOINT` | OpenAI-compatible provider base URL for `/v1/ai` & `/v1/ai/stream` proxy (must pair with `--ai-model`; exempt from `--allow-target` and never follows redirects). Blank keeps UI AI actions off. |
| `--ai-model <name>` | `CYBERAPI_BRIDGE_AI_MODEL` | Chat completions model name sent through the `/v1/ai/stream` proxy (must pair with `--ai-endpoint`). |
| `--ai-api-key <key>` | `CYBERAPI_BRIDGE_AI_API_KEY` | Optional bearer API key kept on the bridge (prefer the env var or Secret; never sent to browsers). |
| `--ai-rate-limit <n>` | `CYBERAPI_BRIDGE_AI_RATE_LIMIT` | Maximum `/v1/ai/stream` calls per account per 60 seconds, `20` by default. |
| `--insecure-cookie` | | Leave `Secure` off the login cookie, for plain HTTP on your own machine. |
| `--www <dir>` | | Serve this directory as the page instead of the built-in one (development). |
| | `RUST_LOG` | How much to log: `info` by default, `debug` for more. Logs go to standard output. |

`cyberapi-bridge --help` lists them too.

## The first administrator

While the database has no account, the bridge logs a setup token on every start:

```
INFO cyberapi_bridge: no account yet: make the first administrator with this setup token setup_token=…
```

Open the page; it asks for the token, a name, a display name and a password, and makes that account a system administrator. From then on the token does nothing, and new accounts come only from invitations. The token is random on each start unless `CYBERAPI_BRIDGE_SETUP_TOKEN` sets it; wrong tokens are slowed down.

When a system administrator signs in for the first time (in the web app, or the first time from the desktop app), a **Deployment self-check** dialog runs live checks on the bridge for database connectivity, whether `--allow-target` permits private/intranet ranges, OpenID Connect reachability, Git mirror push access, AI endpoint connectivity, and monitor scheduler status, reporting **OK** / **Unconfigured** / **Error** with links to the corresponding sections of this guide. Results are not saved on the server; system administrators can re-open **Deployment self-check…** anytime from the Settings menu (and desktop **Settings → Server**).

## HTTPS behind a reverse proxy

Let the proxy terminate TLS and pass everything to the bridge. Two settings matter: request bodies up to 64 MB (the bridge's own limit), and a read timeout above the app's default request timeout of 300 seconds, so a slow API's answer is not cut off by the proxy first.

```nginx
server {
    listen 443 ssl;
    server_name cyberapi.example.com;
    ssl_certificate     /etc/ssl/cyberapi.example.com.pem;
    ssl_certificate_key /etc/ssl/cyberapi.example.com.key;

    client_max_body_size 64m;

    location / {
        proxy_pass http://127.0.0.1:7380;
        proxy_set_header Host $host;
        proxy_read_timeout 600s;
        proxy_send_timeout 600s;
    }
}
```

**Event streams** (*0.2.2*). An API whose answer is an event stream (`text/event-stream`) is passed to the page as it comes, on `POST /v1/send/stream`. The bridge marks that answer `X-Accel-Buffering: no`, so nginx passes it on unbuffered; another proxy must not buffer responses on that path either (Caddy and Traefik stream by default). The stream ends when the reader stops it, when nothing comes for the request's read timeout, or at 64 MB; while it lasts it is one of the account's 16 requests in flight, and the proxy's read timeout applies to the gaps between its pieces.

**Under a sub-path** (*0.2.2*). To live at `https://example.com/cyberapi/` beside other applications, start the bridge with `--base-path /cyberapi` (or `CYBERAPI_BRIDGE_BASE_PATH=/cyberapi`) and let the proxy pass the path on as it is:

```nginx
    location /cyberapi/ {
        proxy_pass http://127.0.0.1:7380;
        proxy_set_header Host $host;
        proxy_read_timeout 600s;
        proxy_send_timeout 600s;
    }
```

The bridge then answers under `/cyberapi/` only, sends `/cyberapi` on to `/cyberapi/`, and keeps the login cookie to `/cyberapi/`, so the other applications on the host name never receive it. A proxy that strips the prefix instead (`proxy_pass http://127.0.0.1:7380/;`, Caddy's `handle_path`, Traefik's `StripPrefix`) also works with no base path, since the page addresses everything relative to itself; the cookie is then the whole host's.

**Failed sign-ins are counted per account name (5 in 15 minutes) and per client address (30 in 15 minutes).** Behind a proxy the bridge sees only the proxy's address, so the per-address count is everyone's together: 30 failed sign-ins from anyone hold back every sign-in until the window passes. Limit `/v1/login` at the proxy by the real client address as well, for example with nginx's `limit_req`.

## Where requests may go

The bridge sends the page's requests itself, from where it runs. It sends to **public addresses only** (*0.3.1*; 0.2.2 and 0.3.0 also reached private networks, and through 0.2.1 public addresses only). It refuses private networks (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), carrier-grade NAT (`100.64.0.0/10`), IPv6 unique-local (`fc00::/7`), the benchmarking range (`198.18.0.0/15`, where a fake-IP proxy answers), **its own host** (loopback `127.0.0.0/8`, `::1`, where services trust whoever calls), **its link** (link-local `169.254.0.0/16`, `fe80::/10`, among them the cloud metadata address `169.254.169.254`, which hands out the machine's credentials), and unspecified, multicast, broadcast and reserved addresses. The check is on the address a name resolves to, and again on every redirect. A refused request names that address and says the server sends to public addresses only; the page repeats it under the error, in the reader's language.

Whoever can sign in can therefore reach public addresses from the bridge's machine, and nothing on the network around it.

- A private range, or a service on the bridge's own host, is named with `--allow-target`: `CYBERAPI_BRIDGE_ALLOW_TARGETS=10.1.0.0/16,192.168.10.0/24` or `127.0.0.1/32`. In a container, `127.0.0.1` is the container itself; an API on the host is reached at the host's address.
- `--public-only` (`CYBERAPI_BRIDGE_PUBLIC_ONLY`) has been accepted since *0.2.2*. Since *0.3.1* the bridge sends this way without it, and setting the variable to false does not open private networks.

Ranges are written as addresses (CIDR), not names: the check is on what a name resolves to, so a name allowed by itself could lead anywhere. Each account has at most 16 requests under way at once, and all accounts together at most `--max-sends` (64 by default, *0.4.1*); more are answered "busy" at once rather than queued. Requests sent by scheduled monitors, their outgoing notification webhooks, and project-change sync notifications obey the same target rules and draw from the `--max-sends` pool (*0.7.1*).

The bridge connects to every server itself: it does not go through a proxy, neither one in its environment (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`) nor the desktop app's proxy setting, which a page's requests do not carry. A proxy would see past the checks above, which are on the address the bridge connects to.

The desktop app sends its requests from the computer it runs on, even for server projects, so none of this applies there.

## Accounts, teams and invitations

- **Accounts come from invitations.** In the page's settings menu (the gear), a system administrator opens **Accounts…** to create an invitation link for a new account with only its own space, mark an account as a demo account (cannot change its own password), reset a password, disable an account, or inspect active session counts and **Force sign out** all of an account's sessions. A team's owner or admin opens **Teams…** to create a link that also joins the team with a chosen role (only an owner can invite another owner). A link works once, for 7 days, and can be taken back until it is used. The program sends no email: copy the link to the person, who opens it and chooses a name, display name and password.
- **Spaces and teams.** Every account has a personal space no one else can join. Teams have owners, admins and members; members edit the team's projects, owners and admins manage them.
- **Sharing a project.** A project's **Access…** menu shares it with another account or team as Viewer, Editor or Manager, or moves it to another team. Viewers see but do not change it.
- **Sessions.** The sign-in forms have "Keep me signed in for 30 days" (*0.2.2*), ticked by default. Unticked, the login ends when the browser closes, and on the bridge within 12 hours even while it stays open. The desktop app's sign-in is always kept for 30 days. Expired sessions are removed every hour. Signed-in users can open **Active sessions…** from the account menu (or desktop **Settings → Server**) to inspect active Web and Desktop sessions (device/browser summary, IP address, last active time, and expiry) and revoke individual sessions or sign out all other devices.
- **Single sign-on** (*0.4.1*). With `--oidc-issuer`, `--oidc-client-id` and `--oidc-client-secret` the sign-in page and the desktop offer OpenID Connect (authorization code with PKCE). The provider must put `email` and `email_verified` in the ID token (`openid email`); the account's name is that email, and it has to exist already — an invitation still creates it and sets its password. The first successful sign-in links that one account; a subject already linked signs in on its own, and the password still works. Issuer and subject must each fit 255 characters. RSA (RS256, RS384, RS512, PS256, PS384, PS512) and EC (ES256, ES384) are accepted; EdDSA is not. A provider on a private network needs `--allow-target` for that range. A single sign-on session is kept for 30 days. Behind a proxy, set `--oidc-redirect` to the public callback URL, because the bridge otherwise builds it from the request it sees.

System administrators manage accounts but see only the projects shared with them.

## Signing in from the desktop app

The desktop app can sign in to the same server: **Settings → Server**, the page's address (`https://cyberapi.example.com`, or with its sub-path), then a name and password. When that server offers single sign-on, the same form has **Sign in with single sign-on**. Accounts are made in the page; the desktop only signs in.

- The address must be reachable from the desktop with a certificate the system trusts. The desktop always checks it, also when its own settings let requests skip certificate checks.
- Once signed in, the home page lists the account's server projects beside this computer's own. Each is copied to the computer, edited there, also offline, and sent to the server when you sync; if someone else changed it meanwhile, you choose whose version to keep.
- Requests, response history and cookies stay on the computer; the desktop's sign-in is kept in `server.json` in its data directory, not in the projects' database and not in backups.

## AI assistants (MCP)

*0.2.2.* The bridge is a [Model Context Protocol](https://modelcontextprotocol.io) server at `/v1/mcp` (below the sub-path, if any), so Claude Code, Cursor or another MCP client can read your API projects. It answers JSON-RPC over plain HTTP: one request, one reply, no stream and no session; it has tools, not resources or prompts.

**Tokens.** An assistant signs in with an **MCP token** of an account, never with its password. Open the settings menu → **MCP Tokens…**, name the token after the machine or the client (`claude-laptop`), pick how long it lasts (30 or 90 days, a year, or until revoked) and issue it. The token (`cat_…`) is shown once, with the line that adds it to Claude Code; the bridge keeps only its SHA-256. An MCP token never signs in to the web app or `/v1/store` / `/v1/send` (beyond `/v1/mcp`, it also authenticates `/v1/mock/…`, `/v1/docs/…`, and `/v1/cli/project`), and revoking it in the same dialog shuts its client out at the next call. Tokens go with their account: a disabled account's sign nobody in.

```bash
claude mcp add --transport http cyberapi https://cyberapi.example.com/v1/mcp \
  --header "Authorization: Bearer ${CYBERAPI_MCP_TOKEN}"
```

**What it can do.** The token sees what its account sees, and its tools read: `list_projects`, `list_apis` (a project's folders and APIs, each with its path and id), `get_api` (an API's saved request, with the headers, auth and inherited scripts it takes from its folders and project, its own `preRequestScript` / `postResponseScript`, its assertions, what it is for and its examples (*0.3.1*)), `get_variables` (environment variables, custom variables and global headers, each with the named environment it is in; the project's named environments, and the one the account sends in) and `get_history` (an API's latest responses). A token issued with **May send requests** also has `send_api`, which executes any pre-request and post-response scripts in the isolated `--script-worker` sandbox (`env_clear()`, `1,000 ms` hard kill timeout, `64 MiB` heap limit, `2 MiB` script response body cap), sends the saved API from the bridge with the project's variables and the calling account's persisted session runtime values — in the named environment it is given, or else the one the account last chose in the project (*0.2.2*), subject to [where requests may go](#where-requests-may-go) and to the account's requests at a time — updates that account's session runtime values without bumping project revision, and keeps the response in the account's history. When the API has assertions enabled or `pm.test` checks in scripts, that answer also lists each assertion, `scriptTests`, and secret-masked `console` output — and those results are not kept in the history (*0.3.1*). Scheduled monitors execute scripts in the same `--script-worker` isolation with an ephemeral per-run runtime layer that is discarded afterwards. An authorization-code sign-in is not done from here: `send_api` does not open a browser, and with no refresh token the answer says to authorize in the desktop app first (*0.3.1*). It sends only in projects where the account is at least an editor. A token issued with **Allow changes** (*0.3.1*) also has `create_api` (an API in a folder or at the top level, with the request given) and `update_api` (what it is given of an API's request — method, URL, query, headers, body, `preRequestScript`, `postResponseScript`, description — replaces what it had; a new name renames it), in projects where the account is at least an editor; nothing deletes. Without it, nothing a tool does changes a project.

**What it is shown.** Values that look like secrets — headers such as `Authorization` and `Cookie`, the passwords, tokens and API keys an API signs in with, variables and form or JSON fields named like a token, a key, a password or a secret — come back as `***`; a value written with a template (`Bearer {{TOKEN}}`) is shown as written. Bodies are cut at 8 KB, a whole answer at 200 KB, and a body that is not text is described, not shown. An account makes at most 120 calls a minute, and every call is a line of the bridge's log (`mcp call`, with the account, the token's name and the tool).

**CLI direct execution (`POST /v1/cli/project`).** `cyberapi-cli` can fetch and run any visible server project directly in CI without exporting files first:

```bash
CYBERAPI_SERVER=https://cyberapi.example.com \
CYBERAPI_TOKEN=cat_… \
CYBERAPI_SECRET_API_KEY=… \
  cyberapi-cli run --project "Shop API" --plan "Smoke Flow" --junit results.xml
```

`POST /v1/cli/project` (mounted below `--base-path` when set) accepts **only** a `cat_…` MCP token via `Authorization: Bearer cat_…` or `X-CyberAPI-Token: cat_…` headers (rejecting browser cookies, desktop bearer tokens, and query tokens with `401`), shares the 120 calls/minute per-account MCP rate limit, resolves `project` by exact ID first then case-insensitive name (returning `400` listing matching `<id> (<name>)` entries when ambiguous, or `404` when absent/unshared), and returns `CliProjectSnapshot` (`collection`, `revision`, `config`) with every `secret_variables` value scrubbed to `""` (never reading any account's `PrefStore` secret values or OAuth tokens). `cyberapi-cli` injects secrets via `--secret NAME=VALUE` or `CYBERAPI_SECRET_*` on the runner and sends requests directly from the machine running the CLI (not through `/v1/send`). See [The command line](./CHECKS.md#the-command-line).

## Upgrading

1. Back up the database ([Backups](#backups)).
2. Change the image tag and `docker compose up -d`, or replace the binary and `systemctl restart cyberapi-bridge`.

`cyberapi-bridge --version`, and the first line it logs, say which build runs: a release's version and commit, `0.2.2 (abc1234)`, or a nightly's version with its day and commit, `0.2.2-nightly.20261024.137a858` (*0.2.2*). The new version brings the schema up to date on start. **An older bridge does not start on a database a newer one has upgraded**, so going back means restoring the backup taken before. Read [`CHANGELOG.md`](../CHANGELOG.md) for what changed. Sessions survive the upgrade; a page already open keeps the version it loaded until it is reloaded, so reload it.

**Upgrade the team's desktop apps with the bridge** (*0.2.2*). Each version keeps projects in a shape it names with a number, which goes up when a version keeps something new in them. A client of an older shape than the bridge's — a desktop app not yet updated, or a page left open across the upgrade — may still open and read server projects, but its changes to them are refused with a note to update the app or reload the page: it would write a project without what it cannot read, dropping other people's settings. Clients from before 0.2.2 do not say their shape and count as the first.

## Backups

Everything the server keeps is in its database: back it up as you back up any database (`pg_dump`, `mysqldump`, or your provider's snapshots). Two things are not in it:

- **Unsynced edits made in a browser** to a server project are a draft in that browser's local storage until synced.
- **The desktop's copies** of server projects, and its own projects, are in the desktop's data directory; the desktop's own backup covers them.

*0.3.1.* Besides the backups, the server keeps each project's last 50 versions: what it was before each time it was replaced whole — a sync, an upload, a version put back (the `project_versions` table). An editor puts one back from the project menu, Versions…; that keeps the project as it was too. Pending and closed change reviews live in the `change_reviews` table (with secret variable values stripped) and are backed up with the rest of the database.

## Git mirror

*0.7.1.* With `--git-mirror-url`, the bridge maintains a **one-way mirror** of server projects to a remote Git repository without touching local/desktop-only projects. Secret variables stay masked just as in directory exports, and response history, cookies, user preferences and OAuth tokens are never written to Git.

- **Layout and commits.** Each mirrored project lives in `<team-name or personal-username>/<project-slug>-<first 8 chars of id>/` in CyberAPI's deterministic YAML directory format. Renaming a project or moving it between teams renames its subdirectory, and deleting a project deletes its subdirectory. Every committed revision (`r1`, `r2`, …) produces one Git commit titled `<project name>: r<revision> by <username>`, with the editing account as commit author and `--git-mirror-committer-name` / `--git-mirror-committer-email` as committer.
- **One-way and non-destructive.** The bridge never reads changes back from the Git repository and never force-pushes. If another commit landed on the remote branch meanwhile, it fetches the tip, replays the project's subdirectory update on top of it, and pushes normally. To bring manual Git edits back into CyberAPI on a Git-mirrored project, editors can also choose **Import from mirror repository…** from the project menu (`⋯`), `+` menu, or Command Palette (`⌘/Ctrl-K`) to fetch the latest commit of that project's subdirectory directly into the ID-aligned diff preview dialog (or export/clone and import the directory manually).
- **Failures never block sync.** Because the repository URL is operator-configured, private and intranet Git servers are reached without adding them to `--allow-target`. If a push fails, syncing and editing continue as normal; the failure is logged, **Versions…** flags the affected revisions as **Mirror not pushed**, and the bridge retries in the background and catches up every missed revision together on the next successful push (up to the newest 100 queued revisions per project). Across multiple replicas backed by PostgreSQL or MySQL, a database advisory lock ensures only one replica pushes at a time.
