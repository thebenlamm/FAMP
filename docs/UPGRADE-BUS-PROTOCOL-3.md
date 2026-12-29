# Upgrade FAMP from bus protocol 2 to 3

Use a maintenance window on every participating host. The new FAMP client,
broker, and gateway use protocol 3. A protocol-2 process cannot connect to a
protocol-3 broker or vice versa. This runbook is for an approved deployment
of a reviewed commit from the combined Codex wake and personal network branch.

## 1. Back up the current deployment on every host

Before changing a binary, record the running broker and gateway service
definitions, the executable paths in those definitions, each host's FAMP
socket and data paths, and the paths used by the MCP entries and Stop hooks.
Resolve symlinks and retain the original links and targets. Include
`famp-relay` in the backup where it is managed alongside these binaries.

Create a private backup directory with `umask 077`. Copy the current
`famp` and `famp-gateway` binaries from their actual service paths into it.
If MCP, hooks, or the shell use separate copies, back those up individually.
Record their versions and SHA-256 digests. A version string alone may not
identify the installed build.

Back up the Codex user config and each affected project's `.codex/hooks.json`,
the Claude Code and Grok MCP and hook files or plugin versions, and the
platform service files and settings. Record the previous Codex
`features.daemon_auto_start` setting, including whether the key was absent.
Keep these backups local and protected.

## 2. Stage the new binaries on all hosts

On each host, build the same reviewed commit for that host's OS and
architecture. Keep the staged binaries separate from the installed paths.

```sh
git rev-parse HEAD
cargo build --release --locked -p famp -p famp-gateway
target/release/famp --help
target/release/famp connect --help
target/release/famp network --help
target/release/famp doctor --help
target/release/famp pair --help
```

Confirm protocol 3 in `crates/famp-bus/src/proto.rs` and record the staged
binary digests for each host. Confirm each gateway service command supplies
its existing recipient allowlist path and local broker socket. Review
`famp network print-unit` if the service uses the personal network setup.
Keep the existing identity, certificates, keys, allowlists and peer mappings.

## 3. Quiesce traffic and switch all executable paths

Pause sends and network onboarding. Close the FAMP-enabled agent windows
cleanly and record their existing identities and joined channels. Stop the
gateway services on every participating host. Use the service labels found
in step 1. Network-managed deployments typically use
`systemctl --user stop famp-gateway.service` on Linux or
`launchctl bootout "gui/$(id -u)/com.famp.gateway"` on macOS. Record how
each service will be started again, including any custom unit or plist.

Take a consistent snapshot of the FAMP data according to the host's backup
procedure, including the durable mailboxes. Retain the original path and
permissions. Use the snapshot only if rollback requires data recovery.

Place both staged executables at the paths used by the broker, gateway,
MCP configurations and hooks. Use the site's atomic executable replacement
procedure so a launch cannot open a partially copied binary. Where all those
paths resolve to the standard Cargo bin directory, `just install-all` from the
reviewed checkout is the repository's paired installer. Verify the digests
at the deployed paths before starting services.

## 4. Refresh host wiring

Run the installers using the deployed `famp` path. Run Codex installation from
each project or supply `famp install-codex --project <project>`. Review the
generated command paths and confirm project hook trust before reopening it.

For a legacy Claude Code setup, run `famp install-claude-code` to refresh the
Stop hook and MCP entry. For a plugin-managed setup, deploy the plugin version
matched to the reviewed checkout. For Grok, use `famp install-grok` or deploy
its matching plugin according to the existing setup. Keep a single active
integration per host application.

Enable native Codex wake only with operator approval. In the Codex user
config, set `daemon_auto_start = true` under the existing `[features]`
table. Reopen Codex so it joins the shared app server. If its shared app
server is already running, close its windows and restart that daemon in
the maintenance window using the Codex app-server daemon controls. With
auto-start off, the installed Stop hook remains the fallback.

## 5. Restart and validate

On every host, use the deployed binary to run `famp daemon restart` and
`famp daemon status`. Verify the expected broker build and socket and confirm
that a protocol-3 client can query it successfully. Resolve any version-skew
error before starting gateways. Start each gateway with its recorded service
manager and verify it reaches ready and connects to its local broker.

Open new agent windows and register each original identity through MCP.
Rejoin channels with `famp_join`. Broker restart clears registrations and
channel memberships. Check the inboxes and confirm queued messages remain
readable. Send a controlled local test and a cross-host test in both
directions. Confirm the gateway starts with its intended allowlist.

For a signed-in Codex window with native wake enabled, verify that registering
reports `wake_readiness: "native"` and that the registering turn ends. Send
one message while idle and one during a turn. Check that the notification
appears in that window, and confirm `famp inspect wake --identity <name>`
reports native wake. Verify that a separate `listen:false` test window
receives mail without waking.

## Roll back as a coordinated change

1. Pause sends, close the new agent windows, and stop gateways on all affected
   hosts. Preserve the current FAMP data before any restore.
2. Restore both saved binaries, links, and service paths as a matched set on
   every host. Restore prior MCP entries, hooks, plugin versions, service
   files, and Codex config, including the previous daemon auto-start setting.
3. Restart the broker with the restored FAMP binary. Verify protocol-2 clients
   can connect before starting the restored gateways. Reload service
   definitions where applicable and confirm each gateway is healthy.
4. Reopen agent windows, re-register their identities, rejoin channels, and
   repeat the local and cross-host delivery checks. Reconcile any queued
   messages before resuming traffic. If data recovery is necessary, inspect
   the preserved state and backup first so mail received during the trial
   can be retained.
