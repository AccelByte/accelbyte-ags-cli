# Changelog

All notable changes to the AGS CLI are recorded here. This file starts at 0.5.0; for
earlier versions see the [releases page](https://github.com/AccelByte/accelbyte-ags-cli/releases).

## Unreleased

## 0.5.7 — 2026-12-09

### Added

- `ags crash-reporting` is for the AGS Crash Reporter. It reads crash reports and their
  logs, groups of similar crashes, FPS drops with their frame times and likely cause, and
  game sessions with their crashes, FPS drops and profiler charts. It also reads the
  studio's crash and FPS drop usage for the current month and the crash reporter CLI and
  SDK releases, reads and updates a namespace's crash reporting settings, and queues bulk
  deletes of crash reporting data and reads their jobs.
- `ags ams-insights` reads the memory and CPU analysis that AMS Insights makes from AMS
  server captures and server images: the namespace status and settings, capture guidance,
  captures and images. `captures list` and `images list` print one row per item, and
  `--page-all` follows their pages to the end.
- The bundled IAM spec is refreshed to IAM 7.45.0 (AGS 2026.7), and `ags iam` gains these
  commands. `studio-domains` and `studio-sso-domains` need AGS 2026.7 running in
  multi-tenant mode, and they work on a studio namespace (on the publisher namespace
  only `studio-domains list` works). On an older environment they return 404.
  - `ags iam studio-domains` (`create`, `list`, `verify`, `delete`): claim a domain for
    your studio and prove you own it with a DNS TXT record.
  - `ags iam studio-sso-domains` (`create`, `list`, `update`, `delete`): Admin Portal single
    sign-on for a verified studio domain and a login platform.
  - `ags iam input-validations` reads and changes the rules per namespace:
    `list-by-namespace`, `update-by-namespace` and `reset-by-namespace` (admin), and
    `get-by-field` (public). `list-by-namespace --api-scope public` lists the public rules.
  - `ags iam client-config update-module-package` sets the package info of a permission
    module.
  - `ags iam platform-credentials get-defaults` shows the built-in default settings of a
    login platform.
  - `ags iam oauth2`: `get-consent-details` and `submit-consent` for the OAuth consent page,
    `register-dynamic-client-by-namespace` for dynamic client registration in a namespace,
    and `get-authorization-server-metadata-by-namespace` for a namespace's OAuth
    authorization server metadata.
  - `ags iam users`: `create-platform-invite`, `check-platform-invite` and
    `accept-platform-invite` for a studio sign-up from a platform account, and
    `get-platform-web-reauth`, `process-platform-web-reauth-callback` and
    `process-platform-web-reauth-redirect` for platform web re-authentication.
- `ags challenge` now covers the challenge service of AGS 2026.7. A new resource,
  `retention`, has `get` and `update` for a namespace's cleanup mode for expired
  challenge records. New admin methods: `challenges get-slots`, `goals move-to-slot`,
  and `progress list-failed-grants`, `grant-failed-rewards`, `cancel-failed-rewards`
  and `update-streak`. New public methods for the signed-in player: `progress
  restore-my-cycle` and `reset-my-streak`. `challenges delete-tied` accepts
  `--safe-delete`, and `progress evaluate` accepts `--include-one-time-event`. The
  request body of `challenges create` and `challenges update` accepts the new
  challenge fields `model` (`cumulative`, `fixedCalendar` or `streak`), `startMode`,
  `holdWindow`, `onTrackEnd` and `recovery`. `model`, `startMode`, `holdWindow` and
  `onTrackEnd` cannot change once a challenge is live. On an environment whose
  challenge service is older than AGS 2026.7, the `retention` commands,
  `list-failed-grants`, `grant-failed-rewards`, `cancel-failed-rewards`,
  `update-streak`, `restore-my-cycle` and `reset-my-streak` return 404, and the
  service may ignore the new body fields, `autoClaim` included, without an error. A
  much older challenge service may also lack `get-slots` and `move-to-slot`, and may
  not apply `--safe-delete` or `--include-one-time-event`.

### Changed

- `ags iam oauth2 handle-web-upgrade-forward`: `--client-id` is now optional, as in
  IAM 7.45.0.
- New optional flags since the previously bundled IAM spec: `--app-id` on `ags iam oauth2
  grant-by-platform`, `login-simultaneous` and `verify-platform-token`, and on
  `ags iam users get-platform-link-status`, `link-platform-account` and
  `force-link-platform`; `--code-verifier` and `--redirect-uri` on `ags iam oauth2
  grant-by-platform` and `ags iam users force-link-platform`; `--code-verifier` on
  the public `ags iam users link-platform-account`; and `--issuer-namespace` on
  `ags iam oauth2 authorize`.
- `ags iam bans list-banned-users` now needs the
  `ADMIN:NAMESPACE:{namespace}:BAN [READ]` permission instead of `ADMIN:BAN [READ]`.
- IAM supports the `input-validations` commands that replace the removed ones,
  admin and public, only in publisher and studio namespaces. The admin ones need the
  `ADMIN:NAMESPACE:{namespace}:INPUTVALIDATION` permission instead of
  `ADMIN:CONFIGURATION`.
- `ags iam client-config upsert-permissions`: the IAM 7.45.0 spec requires `package` in
  each entry of `modules` in the `--json` body. The CLI sends the body as you give it and
  does not check this field.
- `ags iam clients create`: the IAM 7.45.0 spec no longer lists `parentNamespace` in the
  request body.
- `ags challenge challenges create`: the challenge service of AGS 2026.7 lists
  `autoClaim` as a required field of the request body. Set it to `true` to grant the
  rewards of a completed goal without a claim call, or to `false` to keep the claim
  step. The spec gives `false` as the default, but a create without the field was not
  tried against a live service, so set it in every script that creates challenges.
  `challenges update` also accepts `autoClaim` and does not require it: leave it out
  to keep the current value. Turning it on with `update` affects only goals completed
  from then on.
- `ags challenge progress list-user-rewards` and `list-my-rewards`: besides `CLAIMED`
  and `UNCLAIMED`, a reward can now have the status `GRANT_FAILED` (the grant failed
  and can be retried with `grant-failed-rewards`) or `VOIDED` (an admin cancelled it
  with `cancel-failed-rewards`, and it is no longer owed). `--status` accepts both
  values. A `GRANT_FAILED` reward is still owed, and `--status UNCLAIMED` does not
  return it. Check scripts that treat every status other than `CLAIMED` as unclaimed,
  and scripts that look for owed rewards with `--status UNCLAIMED` only.
- On Unix, `ags extend app-ui setup-env --force` now keeps the permissions of an existing
  `.env.local` when it overwrites the file, instead of resetting them to 0644; a new file is
  still 0644.

### Removed

- IAM 7.45.0 marks these operations deprecated, and the CLI does not offer deprecated operations:
  - `ags iam users revoke-roles`. Use `ags iam users revoke-role` once per role, or
    `ags iam users set-roles` to replace all of a user's roles at once.
  - `ags iam users assign-role --api-version v3` and `ags iam users revoke-role --api-version v3`.
    Both commands still work without `--api-version`, on v4, which takes the role ID
    and its assigned namespaces in the `--json` body instead of `--role-id`.
  - `ags iam input-validations list`, `update` and `reset` (admin). Use
    `list-by-namespace`, `update-by-namespace` and `reset-by-namespace`.
  - `ags iam input-validations list` and `get` (public). Use
    `list-by-namespace --api-scope public` and `get-by-field`.

### Fixed

- In `ags workflow run`, the player picker of `player-overview` and the reward item
  pickers of `season-pass` no longer skip results. In 0.5.6, with more than 20 results,
  they listed only the first 20 of every 100.
- `ags legal utility get-status` and `ags iam user-mfa get-my-status` now print
  "Found 1 status" for a one-row result. 0.5.6 printed "Found 1 statu".

### Security

- Updated `serde_json` from 1.0.151 to 1.0.157 for published advisories.

## 0.5.6 — 2026-11-30

### Fixed

- `ags auth login` no longer asks for a client ID on an HTTPS Base URL that has a
  built-in public IAM client. On environments that keep admin accounts in the publisher
  namespace, a client from a game namespace cannot sign an admin in, so the CLI now
  signs in with its built-in client from the publisher namespace. `--client-id`,
  `AGS_CLIENT_ID` and a client ID saved in the profile still come first.
- When the token exchange at the end of `ags auth login` fails with HTTP 400
  `invalid_grant`, the error now names the usual cause: IAM looks for your account
  in the namespace of the IAM client you signed in with, and your account is in a
  different one. On a Base URL with a built-in client, when you signed in with a
  client ID you set yourself, it tells you to remove that ID wherever you set it so
  the CLI uses its built-in client. The cause is found even when IAM's error
  message is long.

### Security

- Updated `url` from 2.5.8 to 2.5.9 for a published advisory.

## 0.5.5 — 2026-11-18

### Added

- A workflow `file_picker` input can set `kind: directory` to choose a folder instead of a file.
  The fullscreen picker then shows only folders and offers a "Select this folder" row.
  `kind` defaults to `file`, so existing workflows are unchanged. `ags workflow add` rejects
  `extensions` together with `kind: directory`, since extensions only apply to files.
- `ags namespace-config` manages namespace configuration on the AGS backend
  (`justice-config-service`): config values such as `CORS`, account-profile configs, email
  senders and their domain authentication, email API-key accounts, and email templates. It
  is a separate service from `ags config`, which holds the CLI's own settings.
  `ags namespace-config configs update` replaces the stored value in full and does not merge
  it, so send the complete value: for `CORS`, every field you want to keep, since a field
  left out falls back to the parent namespace's value or is dropped.

### Changed

- The skeleton from `ags workflow template` now shows how to write a local-action step
  (`kind: local` with `action:`) and lists the current action names. It also shows a
  fixed-choice (`enum`) input and lists `form_data` among the field locations.
- The workflow protocol version is now 1.1.0, for the new `kind` field. Workflows that declare
  1.0.0 still run unchanged, but `ags workflow run` notes the version difference until the file
  declares 1.1.0. Earlier versions of `ags` warn when they run a 1.1.0 workflow, and they ignore
  `kind: directory`, so their picker selects files.
- The `--help` of `ags iam clients create`, `update` and `bulk-update` now explains what
  `baseUri` does, in the words of IAM 7.43.3: it names the client as a token recipient for
  audience (`aud`) checks, and has no effect on redirect URIs or CORS.

### Fixed

- The first-run welcome hint no longer tells you to run `ags auth login` when you are already
  signed in, including with an expired session that will refresh on the next call, or when
  the command is itself an `ags auth` subcommand. The rest of the hint is unchanged.
- `ags extend database-tunnel` (and its old name, `ags extend tunnel`) stops on one Ctrl-C
  pressed right after it starts listening. Before, a Ctrl-C at that moment could be missed,
  and the tunnel kept running until you pressed Ctrl-C again.
- `ags ams upload` no longer fails a large upload just because it takes longer than two
  minutes. An upload now runs for as long as data keeps moving and stops when no data has
  moved for 120 seconds, with an error that says so. A storage error at the end of a long
  transfer is now retried, as it is early in the transfer, instead of ending the upload.

## 0.5.4 — 2026-10-28

### Fixed

- `ags auth login` checks the client ID with IAM before the browser step. A client name or a
  mistyped ID is reported in the terminal, and at the prompt you are asked again. A client ID
  from `--client-id`, `AGS_CLIENT_ID` or the profile ends with an error that names where it
  came from. The CLI also warns when the client's redirect URI does not lead back to the login.
- The waiting line of `ags auth login`, and every other progress line, now fits the terminal
  width. On terminals narrower than the line, it used to repeat itself on every redraw.
- Telemetry no longer creates profiles or writes configuration alongside first-run commands,
  preventing intermittent auth and config failures. First-run command events keep an anonymous
  ID in memory until the command creates the profile; telemetry persists the ID only in an
  existing profile directory.

### Changed

- The `ags auth login` prompts show examples: the Base URL example shows the game's Namespace
  ID from the Admin Portal (`<studio-id>-<title-id>`), and the Client ID prompt shows an
  example ID and says to leave it empty to create a new client. The CLI prints which IAM
  client it signs in with, and asks for the new client's ID with its own prompt after the
  create link.
- Telemetry from a profile whose effective base URL (`AGS_BASE_URL`, else the stored one) is
  on `gamingservices.xsolla.com` goes to a separate PostHog project from AccelByte's. Release
  builds compile in that project's key from the `AGS_TELEMETRY_POSTHOG_KEY_XSOLLA` repository
  variable; a build without it sends nothing for Xsolla profiles.

### Security

- Updated `rustls` from 0.23.45 to 0.23.46 for published advisories.
- Updated `rustls-webpki` from 0.103.14 to 0.103.16 and `webpki-roots` from 1.0.9 to
  1.0.11 for published advisories: certificate checks now reject chains through the
  distrusted emSign intermediates.
- Updated `tokio` from 1.53.1 to 1.53.3 for a published advisory.
- Updated `zip` from 7.2.0 to 9.0.5 for published advisories.

## 0.5.3 — 2026-10-19

### Changed

- `ags extend database-tunnel` connects your machine to an Extend database (NoSQL, SQL,
  or Key Value Store). `--resource-name` / `-r` and `--local-port` / `-p` match
  extend-helper-cli. The old name `ags extend tunnel` still works as a hidden
  alias and does not appear in `ags extend --help`; it will be removed in a later
  release, so use `ags extend database-tunnel` in scripts. `--pod-name` is no
  longer a flag on this command; `ags extend remote-debug connect` picks its pod
  itself.
- `ags extend` help uses the same terms as the Extend docs: environment variables and
  secrets, Extend App UI, Extend app container registry, Remote Debug, and container
  logs. The group title stays "Extend platform tooling", and `security-assessment`
  keeps its 0.5.2 description in `ags extend --help`. Shortcut rows still show
  `→ ags csm …`, and shortcut `--help` still includes the Canonical command block.

## 0.5.2 — 2026-10-08

### Added

- `ags auth login` offers to help create an IAM client: press Enter at the Client ID
  prompt and the CLI prints an Admin Portal link to the IAM client form that selects
  the AGS CLI template (a public client with `http://127.0.0.1:8080` as its redirect
  URI). Where the Admin Portal does not have that template yet, the form opens empty,
  and the CLI lists what to enter: Client Type Public, Client Name AGS CLI, and
  Redirect URI `http://127.0.0.1:<port>`. It uses the namespace from `--namespace`,
  `AGS_NAMESPACE`, or the profile, and asks for one otherwise. Browser login only;
  `--grant client-credentials` is unchanged.

- `ags extend logs stream` streams an Extend app's container logs from the CSM
  log-streaming endpoint over Server-Sent Events. Without `--follow` it prints
  recent lines and exits; with `--follow` it keeps the connection open and prints
  new lines as they arrive until Ctrl-C. Supports `--tail-lines` (default 100),
  `--pods` (default 1), `--since-seconds`, and `--previous`. With `--format json`
  every event (log line, lifecycle, reconnect) is one JSON object per line on
  stdout. Reconnects automatically on transient failures (up to 5 per run) with
  exponential backoff and duplicate suppression. `--dry-run` prints the request
  without opening a connection.

### Changed

- `ags auth login --port <port>` warns that the IAM client's redirect URI must be
  `http://127.0.0.1:<port>` when the port isn't the default 8080. IAM redirects the browser
  to the client's registered URI, so a mismatch left the login waiting until the callback
  timeout.

## 0.5.1 — 2026-09-23

### Added

- `ags auth token` prints the current access token to stdout and nothing else, so a
  script can reuse the CLI's session instead of running its own login, for example by
  passing `$(ags auth token)` as the bearer value of the `Authorization` header. Until now
  there was no way to get the bearer out of the CLI — `ags auth status --format json` reports
  `"access_token": "valid"`, and `--dry-run`/`--verbose` print only a redacted header.
  The token is resolved exactly as an API call resolves it (`AGS_ACCESS_TOKEN`, then the
  stored token, refreshed when expired), so the printed token is the one the next request
  would send. With no token available it exits `2` (authentication failure) or `4`
  (identity service unreachable), leaving stdout empty. `--format json` adds
  `expires_at` (Unix epoch seconds) and `source` (`env` / `stored` / `refreshed` /
  `client_credentials`). The token is printed only on stdout and never reaches stderr,
  including under `--verbose`, or telemetry. `--dry-run` is refused with a usage error
  because the command's only output would be a live credential.

- `ags update` checks GitHub for a newer release and prints the upgrade command for the
  detected install method (installer script, Homebrew, or manual). It does not modify the
  installation. Use `--format json` for scripts.

- `ags update --install` downloads the newest release's installer script and runs it for
  this copy after confirmation (`--yes` for scripts). Refuses a copy installed with
  Homebrew when an update is available. Keeps the previous binary as `.old` and restores it
  on failure. The first Ctrl-C restores the previous binary and exits 2; a second Ctrl-C is
  a force quit that exits at once and does not guarantee lock release or installer
  termination. Exit codes: 0 (installed or already current), 1 (usage or Homebrew refusal),
  2 (declined or interrupted), 4 (download failure), 5 (installer failure, verification
  failure, or restore failure). `--dry-run` prints what it would do and sends no request.
  The CLI never updates itself unasked.

- `ags extend security-assessment request` starts a pen-testing engagement for an Extend
  app's endpoints, and `ags extend security-assessment result` downloads a completed
  engagement's report. Endpoints that accept `PUT`, `PATCH` or `DELETE` are listed and
  confirmed before the request is sent, because the assessment may generate test cases that
  modify or delete data through them. `--yes` confirms in non-interactive mode. `--wait` polls
  every 10 seconds until the engagement reaches `COMPLETED` or `FAILED`, bounded by
  `--wait-limit` (default 1800s). A downloaded report is written with `0600` permissions on
  Unix.

- `ags extend create-app`, `deploy-app`, `start-app`, `stop-app` and `delete-app` accept
  `--wait` to block until the operation finishes, with `--wait-interval` (default 10s) and
  `--wait-limit` (default 600s), matching `extend-helper-cli`. This was listed under 0.5.0 by
  mistake. It merged after that release and ships here.

- When a command exists at more than one API version, the output names the version it used.
  The label goes to stderr, so `--format json` output a script parses is unchanged.

### Fixed

- `ags extend <shortcut> --help` now shows the shortcut's own help page, instead of a usage
  line for a command you did not type.
- The `DO_NOT_TRACK` opt-out link now points at `https://donottrack.sh`. The previous domain
  serves unrelated content.
- `ags ams upload` error messages now quote the `--executable` value as you typed it
  instead of the resolved path. A 403 while finalizing or completing the upload now says
  the identity is missing the `Update` action of `AMS:UPLOAD`, instead of implying the
  whole permission is missing.
- The `competitive-multiplayer` workflow briefing no longer tells you to upload the image with
  the retired AMS CLI. The workflow archives and uploads the build itself.
- `ags ams upload --dry-run` now validates and normalises `--upload-url` the same way a
  live upload does. An invalid override now fails the dry run instead of being echoed back
  unvalidated, and a trailing slash is stripped from the reported `upload_base_url`.
- `ags extend deploy-app --wait` and `start-app --wait` no longer poll for the full
  `--wait-limit` when a deployment comes up and then crashes (bad image, failed readiness,
  CrashLoopBackOff). The app's `deployment-down` status is now treated as a failed rollout,
  so the command exits promptly with `deployment failed: deployment-down` (exit `3`) instead
  of a misleading timeout (exit `6`).

### Changed

- `ags ams upload` human output no longer swaps its streams. The result block — Image ID,
  architecture, entrypoint, archive size and upload host, or the `--dry-run` plan rows — now
  goes to **stdout**, and the `Image "<name>" uploaded` banner, along with the dry-run tip,
  goes to **stderr**. Until now it was the reverse, so `ags ams upload ... > result.txt` and
  `--output result.txt` saved the banner and lost the Image ID. Scripts that read the old
  streams will see a change: read the Image ID from stdout, not stderr. The banner still
  prints before the block on a terminal, and `--format json` is unchanged.
- `ags ams upload` writes its first progress line, `Validating <dir>`, as a normal stderr
  line like the lines after it. It was sent as a transient status update, so the next line
  overwrote it on a terminal and it was absent entirely from a captured run.
- `ags extend deploy-app --wait` now confirms the app is reporting the deployment this
  command created before trusting any terminal state. Previously the wait evaluated
  `appStatus` alone, so its correctness depended on CSM setting `deployment-in-progress` in
  the same transaction as the deployment insert — an ordering the CLI cannot enforce and had
  no test against. Confirming OUR deployment id first means a later change to CSM's write
  ordering, or a concurrent deploy by another actor, cannot produce a false success. This is
  hardening of the (unreleased) `--wait` feature, not a fix for shipped behaviour.
- A `--wait` timeout exits with code `6`, distinct from an API error (`3`), on both the Extend
  app lifecycle commands and `security-assessment request`, so a CI
  caller can tell "the wait timed out, the operation may still land" from "the rollout
  failed, do not retry" without matching message text.
- The CSM spec now bundles the v5 operations for the Extend app lifecycle —
  create-deployment, delete-app, get-app, start-app, stop-app, and list-images. As v5 is the
  highest bundled version it becomes the default, so `ags extend deploy-app`, `delete-app`,
  `get-app-info`, `start-app`, `stop-app`, and `list-images` now target their `/csm/v5/...`
  endpoints. Together with `create-app` (already v5), every Extend app-lifecycle command now
  uses the CSM v5 API. Verified end to end against the development cluster.
- `ags extend update-secret` and `ags extend update-var` also **move** from the CSM v2 to the
  v5 secrets/variables endpoints. These are existing commands, so this is a behaviour change;
  the request and response shapes are unchanged from v2.
- The v5 endpoints use the same IAM permission resources as their v2 counterparts
  (`ADMIN:NAMESPACE:{namespace}:EXTEND:APP` / `:DEPLOYMENT` / `:IMAGE` / `:VARIABLE` /
  `:SECRET`, actions unchanged), so moving these commands to v5 does not change what a caller
  must be granted — no role that worked on v2 will start getting 403 after upgrading.

### Security

- Updated `rustls` from 0.23.43 to 0.23.45 for a published advisory.

## 0.5.0-rc.2 — 2026-09-02

Second release candidate for 0.5.0. The first proved the release pipeline itself — the
seven-target build, the checksums, both installers and the Homebrew formula. This one
exists to confirm anonymous usage telemetry actually works in a build produced by that
pipeline, which was added after the first candidate was cut. Like the first, it is not
intended for general use, it is marked as a pre-release, and the update hint does not
advertise it.

## 0.5.0-rc.1 — 2026-09-02

Release candidate for 0.5.0. The contents are those listed under 0.5.0 below. This tag exists
to exercise the release pipeline — the seven-target build, the checksums, both installers and
the Homebrew formula — before the stable release depends on it. It is not intended for general
use, it is marked as a pre-release, and the update hint does not advertise it.

## 0.5.0 — 2026-09-02

The first release since 0.4.0 on 21 July 2026. It adds three large areas of new functionality,
all released as early preview, and it changes how the CLI is installed and updated.

### Highlights

| # | Change | Status |
|---:|---|---|
| 1 | `ags extend` — the Extend Helper CLI commands, inside AGS CLI | Early preview |
| 2 | `ags ams upload` — the AMS CLI image upload, inside AGS CLI | Early preview |
| 3 | Custom workflows written in YAML, added and run from your own files | Early preview |
| 4 | Install and upgrade with one command on macOS, Linux and Windows | Generally available |
| 5 | The CLI now tells you when a newer version exists | Generally available |

### About the early preview features

Command names, flags and file formats may still change in these three areas, so we would hold
off building automation on them for now. If you run into anything, please tell us.

### Added

- **`ags extend` (early preview).** The commands from `extend-helper-cli` are now available
  inside AGS CLI, so one tool covers both.
- **`ags ams upload` (early preview).** The AMS CLI image upload, so a dedicated-server build
  becomes an AMS image without a second tool.
- **Custom workflows in YAML (early preview).** Workflows can be written in your own files,
  registered, and run.
- **Install and upgrade in one command.** Shell, PowerShell and Homebrew installers, built by
  cargo-dist for all seven supported targets.
- **Update hint.** The CLI reports when a newer version exists.
- A one-time hint on first run, pointing at the commands most people need first.
- `ags extend tunnel` and `ags extend remote-debug connect` report session events while they
  run, so a long session shows progress instead of appearing frozen.
- `ags extend remote-debug disable` is a real command and asks for confirmation before it
  restarts a running app. `--yes` skips the question.
- The bundled CSM specification is refreshed to v1.34.0, adding four operations.
- The Extend Helper Service specification is bundled, so its operations are addressable.
- `ags describe` reports file-picker inputs in its envelope, so a tool reading the catalogue
  sees them.

### Changed

- A stored token is now bound to the client that minted it. `ags auth refresh` refuses a token
  minted by a different client and the CLI re-mints instead of reusing one, so switching between
  clients no longer produces confusing authorisation failures.
- The workflow step review honours edits to fields bound to a constant and to fields that come
  from an earlier step, so an edit made in the review screen is no longer discarded.
- Malformed workflow steps return an error instead of stopping the process.
- The workflows directory is created with owner-only permissions, so registered workflow files
  are not readable by other users on a shared machine.
- Docker output shown by a workflow step is sanitised before display, so control characters in
  a container's output cannot alter your terminal.
- Anonymous usage measurement is built in and active in this release, with values redacted by
  default and a `DO_NOT_TRACK` opt-out. See [Telemetry](README.md#telemetry) for what is and
  is not collected.

### Fixed

Most of the fixes in this release are on code that has not been released before, so they are not
listed. These are the fixes to behaviour that existed in 0.4.0:

- Workflow step review edits were discarded for constant-bound fields and for fields taken from
  an earlier step.
- A malformed workflow step could stop the process instead of reporting an error.
- The workflows directory was created with default permissions rather than owner-only.

### Install

```sh
# macOS and Linux
curl --proto '=https' --tlsv1.2 -LsSf \
  https://github.com/AccelByte/accelbyte-ags-cli/releases/latest/download/accelbyte-ags-cli-installer.sh | sh

# Windows, in PowerShell
powershell -ExecutionPolicy Bypass -c \
  "irm https://github.com/AccelByte/accelbyte-ags-cli/releases/latest/download/accelbyte-ags-cli-installer.ps1 | iex"

# macOS and Linux, with Homebrew
brew install accelbyte/tap/ags-cli
```

The installers place `ags` in `~/.cargo/bin` on macOS and Linux, or
`%USERPROFILE%\.cargo\bin` on Windows. The archive downloads are unchanged — the installers are
an addition, not a replacement.

### Known issues

- **The binaries are not signed.** macOS shows a Gatekeeper warning and Windows shows a
  SmartScreen warning the first time you run `ags`. On macOS, open System Settings, Privacy and
  Security, and choose Open Anyway. On Windows, choose More info and then Run anyway.
- **`docker login` fails on native Windows with Docker Desktop.** The Windows credential store
  cannot hold a secret larger than 2,560 bytes and the token is larger than that, so
  `ags extend docker-login` and `ags extend image-upload --login` both fail. 0.5.0 explains the
  cause when it happens. Use WSL2 as the workaround.
- **`ags extend remote-debug connect` can report an expired refresh token.** Seen on one Windows
  setup where `ags auth status` reported both tokens valid and `ags extend tunnel` worked against
  the same app. Not reproduced elsewhere. Log in again, and report it if it persists.
- **0.4.0 does not know that 0.5.0 exists.** The update hint was added after 0.4.0 was released,
  so a 0.4.0 installation will never announce this release. Upgrade using one of the commands
  above. From 0.5.0 onward the hint works.

### Compatibility

- No command that existed in 0.4.0 has been removed or renamed.
- Migration shortcuts under `ags extend` are a convenience for people moving from
  `extend-helper-cli`. The `ags csm …` address each one forwards to is the address to use in
  scripts.
- **Archive names and format have changed, so an existing download script needs updating.**
  0.4.0 published `ags-<target>.tar.gz` with the binary at the archive root. 0.5.0 publishes
  `accelbyte-ags-cli-<target>.tar.xz` — a different name, compressed with xz rather than gzip,
  and extracting into a directory named after the archive, with `ags` inside it. The Windows
  `.zip` is the exception: it still holds `ags.exe` at the root. A `.sha256` still sits beside
  every archive, and a combined `sha256.sum` is now published too.
- A workflow file that does not declare `workflow_protocol_version` still loads and runs.
  `ags workflow run` prints a short note saying the file predates the field, which you can
  silence by adding it. Nothing is rejected.
