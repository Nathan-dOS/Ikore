# F28 1B CLI isolation on Windows, 2026-12-14

The manual checks used a disposable directory outside the repository, a cleared child environment, redirected profile, temporary and XDG directories, and separate CLI homes. No developer credential files were copied or inspected. Six planted test files retained their original hashes. No hook marker appeared. All four CLIs were present.

| CLI | Version | Model and paid calls | Observation | Limit |
|---|---|---|---|---|
| Claude Code | 2.1.325 | None, 0 | The executable accepted the help invocation with empty setting sources, strict MCP config, Chrome off and slash commands disabled. | Help does not exercise hooks during a signed-in turn. |
| Codex | 0.155.1 | None, 0 | The default feature list reported both hooks and multi-agent support enabled. The help for exec describes skipping config.toml. The private login status reported no session. | The isolated home and explicit switches are independent protections. A real turn with only the ignore-user-config switch and a planted hooks.json remains pending. |
| Gemini CLI | 0.60.0 | None, 0 | The MCP listing returned no servers with a planted server in the fake user's settings. The installed npm JavaScript entrypoint ran under Node. | No generation, sign-in or live model tool use was tested. |
| OpenCode | 1.18.32 | None, 0 | The native npm entrypoint's pure debug config returned an empty plugin list and no planted server or model. Debug paths located config, data and cache in the isolated XDG directories. | No provider session or model tool use was tested. |

## Signed-in follow-up

Use a fresh PowerShell session for each command below. The commands address the primary account under the default Windows data directory. Set `$data` to the configured Ikore data directory if it differs. The assignments are process-local. Only the CLI should handle login. Do not transplant credentials. These commands are for the developer and were not executed during the checks.

```powershell
$data = Join-Path $env:APPDATA 'com.ikore.desktop\cli-accounts\primary'
```

For Codex, use `$env:CODEX_HOME = Join-Path $data 'codex'` followed by `codex login`. For Claude, use `$env:CLAUDE_CONFIG_DIR = Join-Path $data 'claude'` followed by `claude auth login`. For Gemini, use `$env:GEMINI_CLI_HOME = Join-Path $data 'gemini'` followed by `gemini` and complete the interactive sign-in. For OpenCode, use `$env:XDG_DATA_HOME = Join-Path $data 'opencode'` followed by `opencode --pure auth login`.

The command probes for the individual login methods used help only. Gemini returned general CLI help. The Codex feature listing with `--disable hooks --disable multi_agent` reported both disabled. The installed Codex also accepted those switches with `exec --ignore-user-config --ignore-rules --ephemeral --help`. This verifies parsing and the effective feature flags, without exercising a model. The CLI permission labels remain conservative. Only a workspace copy excluding the Observatory is reported as guaranteed.

Default tests use fixture binaries. The positive control in `host_toolbox::isolated_home_and_hooks` first proves the synthetic launcher can find the planted files. The isolated launches must then leave the marker absent and every planted byte unchanged. The authenticated bridge test uses an in-memory duplex stream. It does not claim a live provider accepted a tool.

## Discovery regression during development

The zero model counts above refer to the isolated manual checks. During an early full test run, registry entries took precedence over the process PATH. The integration tests reached installed CLI executables instead of the intended test doubles. The log included authentication failures in private profiles. It provides no evidence of a completed paid turn and cannot establish that every installed executable stayed offline. Discovery now caches only registry entries and keeps the explicit process PATH first. A regression fixture resolves the same executable name in two directories and asserts the selected path.
