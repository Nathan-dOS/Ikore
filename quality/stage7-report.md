# Etapa 7 — corte definitivo para GPUI

Design references: [public summaries](../docs/adr/README.md); [historical archive context](README.md#historical-design-references).

**Data:** 2026-08-26  
**Plataforma do primeiro corte:** Windows x64  
**Estado:** aplicação exclusivamente GPUI/Rust; distribuição externa ainda bloqueada

## Resultado executivo

- `hvc-app` é a única composition root e o único binário desktop.
- Tauri, React, TypeScript, Vite, Monaco, Zustand, Node e IPC foram removidos.
- O workspace contém somente `hvc-app`, `hvc-core`, `hvc-editor`, `hvc-ui` e
  `hvc-test-support`.
- O teste de integração e o ícone Windows foram transferidos antes da exclusão.
- O `Cargo.lock` não contém Tauri, Wry ou WebKit.
- O ledger histórico preserva a rastreabilidade dos 51 testes frontend para os
  51 cenários Rust equivalentes.
- O código removido é recuperável pelo checkpoint `6a07338`, criado antes do corte.

## Otimizações avaliadas

| Identificador | Mudança | Decisão | Resultado |
|---|---|---|---|
| HVC-GPUI-001 | Reutilizar o dispositivo D3D11 criado ao validar o adaptador | Aceita | teste isolado preliminar reduziu 615,254 ms para 534,180 ms, ganho de 13,177% |
| HVC-GPUI-002 | Desabilitar DirectComposition | Rejeitada | diferença aproximada de 0,334%, sem benefício material |
| HVC-APP-001 | Inicializar `AppCore` em paralelo a `Application::new()` | Aceita | elimina a soma serial de migrations/recovery com a inicialização gráfica; o core só é entregue pronto à UI |
| HVC-APP-002 | Carregar Settings e Logs somente ao abrir/restaurar essas views | Aceita | remove consultas não essenciais da abertura e preserva restauração e ressincronização |
| HVC-APP-003 | Compartilhar o cliente HTTP/TLS entre persistência/LLM e Chat | Aceita | elimina a criação de um segundo cliente no startup sem alterar recovery ou streaming |
| HVC-APP-004 | Tornar todas as entidades e inputs secundários opcionais | Adiada | o custo observado do conjunto é pequeno e a mudança ampliaria risco em foco, IME e restauração das seis views |
| HVC-GPUI-003 | Lazy init de DirectWrite, shaders e pipelines internos | Adiada | alteração extensa do backend gráfico, sem segurança suficiente para o corte; requer matriz própria de GPUs/drivers |
| HVC-GPUI-004 | Chave de cache da medição de texto inclui a largura de truncamento (2026-09-24) | Aceita | corrige a reticência de texto em linha única, que nunca aparecia; texto sem `text_overflow` mantém o comportamento anterior |
| HVC-GPUI-005 | Foco por teclado visível: `Window::focus_visible`, estilo `focus_visible` e tooltip aberto no foco por Tab (2026-09-25) | Aceita | permite navegar pelo Tab com anel de foco só pelo teclado e ler as dicas "i" sem mouse; `.focus()` mantém o comportamento anterior |
| HVC-GPUI-012 | Remove upstream development files and target declarations (2026-12-31) | Pending review | Library and dependencies preserved. See [validation](opt-f0c-repo-cleanup-2026-12-31.md). |

O GPUI vendorizado e o patch efetivamente adotado estão documentados em
[`../third_party/gpui/IKORE-PATCHES.md`](../third_party/gpui/IKORE-PATCHES.md). Não
foram mantidas mudanças rejeitadas no código de produção.

## Aferição curta do corte

O comparativo pré-corte repetiu dez execuções por implementação usando o mesmo
marco da Etapa 6: janela Win32 visível e SQLite criado.

| Métrica P50 | GPUI otimizado | Tauri legado | Redução |
|---|---:|---:|---:|
| Abertura | 247,498 ms | 528,724 ms | 53,190% |
| Memória ociosa | 140,422 MiB | 361,254 MiB | 61,129% |

A primeira execução GPUI chegou a 802,638 ms, evidenciando a influência de
cache, GPU/driver e warmup do sistema. Por isso o resultado demonstra que a meta
de 40% foi atingida nessa rodada e máquina, mas não constitui garantia universal.
O relatório bruto está em
[`reports/stage7-pre-cut-comparison-2026-08-26.json`](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/reports/stage7-pre-cut-comparison-2026-08-26.json).

## Gate técnico

Foram aprovados:

- estrutura exclusivamente GPUI/Rust;
- `cargo fmt --all -- --check`;
- Clippy do workspace com `-D warnings`;
- 186 testes Rust, sendo 185 unitários e 1 integração;
- build release de `hard-vibe-code.exe`;
- smoke Windows com banco isolado, exit code 0 e shutdown gracioso;
- auditoria de 549 pacotes Rust sem licença negada, metadado ausente ou fonte não permitida;
- RustSec com zero vulnerabilidades.

Permanece somente o aviso de incompatibilidade futura de
`proc-macro-error2 2.0.1`, transitivo e já registrado.

## Windows activation follow-up — 2026-09-09

HVC-GPUI-002 records the subsequent `ee89834` startup/activation correction in `third_party/gpui/HVC-PATCHES.md`. Source review confirms normal-window visibility, hidden-window activation and the separate minimized-window restore path. A fresh physical Windows smoke for this patch is deferred; the historical Stage 7 results above do not certify this later change. Current synchronization evidence is in `quality/cerebro-sync-validation-2026-09-09.md`.

## Persistent message text follow-up — 2026-11-08

HVC-GPUI-006 corrects text measurement reuse when a definite wrapping width
becomes unconstrained. Its new `hvc-ui::selectable_message::tests` regression
failed against the earlier condition. Companion message pieces now retain
unchanged unselected text layouts through a local wrapper; the complete
inherited text style and rem size invalidate them, and selected pieces rebuild
the consumed highlight recipe. Full Markdown parsing, content, workload and
speed thresholds are unchanged.

Focused validation: `cargo test --locked -p hvc-ui --lib
selectable_message::tests -- --test-threads=2` passed all 10 selected tests
(five added), with zero failed/ignored and 470 filtered. Before the vendor
condition changed, the narrow-to-intrinsic regression failed; the first
focused run also exposed and corrected two test-fixture issues (a rem change
needed an explicit redraw, and the diff-copy control needed a debug selector).
The confirmed rerun is in `target/companion-final/text-layout-tests.log`.

The following allocation-only refinement borrows the cached Markdown AST and
text in the Companion renderer, allocating owned text only for changed cache
pieces and reserving message-buffer capacity. Existing Workspace/Vault/Notes/
Review consumers retain their original owned-string path. Three new tests
verify borrowed storage, the owned path's moved storage, and matching geometry
across all supported block types. The focused suite then passed 13/13, zero
failed/ignored and 470 filtered; the log is
`target/companion-final/borrowed-markdown-tests.log`. Its release speed result
is not established by these functional tests.

Disposition: **deferred for integration** pending the release speed comparison
and complete delivery gate. The earlier Stage 7 results above do not certify
this follow-up.

## Bounded text measurement follow-up — 2026-11-08

HVC-GPUI-007 replaces the single text measurement with a current state plus
three LRU states, keyed by exact wrapping/truncation constraints. A debug-only
trace established repeated constraint misses; the instrumented sources were
then restored byte for byte to all 965 qualified source hashes before this
implementation began. No diagnostic instrumentation remains in production.

Test-support-only helpers were added first to the single-state implementation.
The new behavioral tests reproduced four-constraint measurements growing from
4 to 16, truncation measurements growing from 3 to 12, and a missed LRU revisit;
the 13 existing message tests still passed. Logs:
`target/companion-final/lru-red-tests-complete.log`.

The focused green rerun passed 16/16 after formatting, with zero failed/ignored
and 470 filtered. The three new cases prove retained measurements stop growing
after warming their exact constraints, enforce the four-state/LRU bound and
preserve truncation/Unicode geometry. Existing style/rem, selection and complete
table/diff-copy scenarios also passed. Log:
`target/companion-final/lru-green-tests.log`.

Disposition: **deferred for integration**, pending strict checks, the complete
regression gate and unchanged-workload release speed comparison. Debug trace
timings and focused functional tests do not establish that gate.

## No-color text background follow-up — 2026-11-09

HVC-GPUI-008 skips unused font-metric queries and glyph traversal only when all
decoration backgrounds are `None`. The guard remains inside `paint_layer`,
preserving its bounds, empty layer operations and draw-order/replay behavior.
Any `Some` background, including transparent colors, keeps the original path;
foreground text, underline and strikethrough are unaffected. No workload,
readiness, warmup or latency limit changed.

Six private GPUI tests were written first. The RED run passed five and failed
only the no-color font-metric assertion. The GREEN run passed all six, zero
failed/ignored and 70 filtered. The same real paint tests cover colored and
transparent quads, mixed ranges, wrapped Unicode, foreground decorations,
overlapping primitive order, exact Scene replay and a balanced layer stack.
Logs are `target/companion-final/no-background-2026-11-09/red-tests-resolved.log`
and `green-private-tests.log`.

The normal `-p gpui` selection cannot execute a non-member's development tests.
A temporary harness therefore adds GPUI membership, omits the unused
`env_logger`, `pretty_assertions` and Lyon-extra development blocks, and resolves
offline only missing dependency edges. Programmatic comparison preserves all
794 package identities (name, version, source and checksum); no package was
added, removed or upgraded. Precise diff, no-use search, metadata and proof are
archived beside the logs. Initial selection/DNS/resolution failures were setup
failures, not the behavioral RED result.

Exact selected command:

```powershell
cargo test --offline --locked -p gpui --lib --no-default-features --features test-support,windows-manifest text_system::line::tests -- --test-threads=2
```

These six vendor tests are outside the default workspace-suite count. The
temporary harness was retained for the following foreground tests, then
restored byte for byte before handoff. No release build,
complete regression gate or speed qualification is claimed for HVC-GPUI-008.
Disposition: **deferred for integration** pending those checks.

## Foreground vertical visibility follow-up — 2026-11-09

HVC-GPUI-009 keeps the foreground paint layer and permits an early return only
when every underline/strikethrough is `None` and the old vertical glyph-guard
predicate cannot intersect the content mask. The envelope repeats Y additions
for every wrap and includes the maximum height of the same font bounds.
Invalid/non-finite values and every `Some` decoration fall through unchanged.
No simple line-bounds rejection, horizontal culling, cadence or fixture change
was introduced.

Stage 1 applied only a private test counter and four behavioral tests. The RED
selection executed ten cases: seven passed and three failed with one or two
unnecessary glyph visits where zero were expected. The `Some` fallback and all
six background cases passed. Stage 2 added the guard and two property/fallback
cases. The GREEN selection passed 12/12, zero failed/ignored and 70 filtered.
It covers overhang/subpixel boundaries, partially visible emoji/wrapped rows,
multiple font heights, decoration fallback, invalid inputs and exact Scene
order/replay. The counter is `cfg(test)` only and creates no release API/state.

The complete vendor lib inventory was then listed: 82 tests. The unfiltered run
passed all 82 with zero failed, ignored or filtered. It includes the 12 focused
cases, so these counts are not additive and remain separate from `test-all`.
Exact complete command, after listing with `-- --list`:

```powershell
cargo test --offline --locked -p gpui --lib --no-default-features --features test-support,windows-manifest -- --test-threads=2
```

Logs, executed source and qualification data are in
`target/companion-final/vertical-culling-2026-11-09/`. The temporary harness
retained the same 794 package identities; after the tests, the root manifest,
vendor manifest and lock were restored to their byte-exact backups. No release
build, full application gate or speed acceptance is claimed for this source.
Disposition: **deferred for integration** pending those checks.

## Paragraph layout and DPI test support — 2026-11-09 continuation

The externally integrated WIP `5a4c830` preserved the new paragraph tests and
HVC-GPUI-010 test hooks, but did not qualify them. Continued work is isolated
on `perf/companion-paragraph-layout` in the primary checkout. The prior
`7559b27` nine-check result remains historical and does not certify this change.

The initial UI selection passed two and failed two: the intended node-count
RED plus a drag endpoint inside the final glyph. Correcting the gesture to
end in the final paragraph's bottom margin preserved the complete-text assert.
With the production renderer unchanged, the corrected RED passed three and
failed only the expected three-versus-two real Taffy-node assertion.

The production callback now returns its existing neutral Div. Paragraph
spacing/typography use that Div directly, removing one redundant node. Other
Markdown branches and the separate owned renderer retain their paths. The
same four tests then passed with exact geometry/caret/style equality, real
1.0/1.25/1.5/1.75/2.0 scales, intrinsic constraints, accumulated height, wrap
thresholds and complete clipboard selection. This is a functional/skipped-work
result, not a release speed claim.

HVC-GPUI-010 retains default test scale 2.0, simulates actual resize/DPI changes
and exposes real frame-node counts only for tests/test-support. All three
private tests passed; the unfiltered vendor library passed 85/85, zero failed,
ignored or filtered, in 0.22 seconds. The three focused tests are included.
The temporary harness preserved all 796 package identities and restored both
manifests and the lock byte for byte; all 966 source hashes matched afterwards.
The all-target metadata attempt encountered uncached locked WASM packages;
member-only metadata and all Windows tests stayed offline/locked without a
download or dependency upgrade. Raw setup/test/restoration evidence is under
`companion-qualification-2026-11-09/dpi-vendor-current/`.

With the normal workspace, all 490 UI tests passed in 90.86 seconds, zero
failed/ignored/filtered. This is separate from the 85 vendor tests. The full
workspace gate, strict checks, native inspection and unchanged-workload speed
qualification remain pending. Disposition: **deferred for qualification**.

Raw current results use non-ignored `.txt` archive names with byte hashes.
The external WIP/cleanup did not retain 29 ignored historical raw logs; 21
retained files match original hashes after a proven EOL conversion and 29
match exactly. No unresolved content/hash mismatch was found in the inspected
archive manifests. See `companion-qualification-2026-11-09/artifact-retention-after-wip.json`.
Historical logs are not reconstructed or represented as currently available.

## Independent paragraph copy gestures

The `01f57c5` complete-gate attempt was manually interrupted during core tests
after independent review found that the new clipboard test could reuse an
earlier clipboard value or complete selection. No production defect or failing
application test triggered the interruption. Its four preliminary checks passed;
the suite and later steps were incomplete. The interrupted log is retained in
`companion-qualification-2026-11-09/stage7-63bc1fd-interrupted/`.

The test now proves an empty selection with a click and sentinel-preserving
copy before each drag direction and SelectAll. All four focused tests passed
with independent gestures in 0.72 seconds, zero failed/ignored and 486 filtered.
The production prefix and five other source files match `01f57c5` after EOL
normalization, as recorded in
`companion-qualification-2026-11-09/paragraph-fusion-e61cdf1/independent-gestures.json`.

The replacement complete gate passed 9/9 on frozen tests-only revision
`608cfd3262e8c7c634f5d02cbb5d9979932c87aa` in 2,007.756 seconds, every step
exiting zero. The suite passed 2,167 tests, zero failed, 23 ignored and zero
filtered in 61 targets. Tests took 1,408.630 seconds including compilation,
release 577.947 seconds and graceful Windows smoke 1.715 seconds. Supply-chain
and advisory checks took 1.912 and 4.861 seconds respectively, with zero
vulnerabilities. The 966 raw source hashes matched `source-ba9bf15.json`, with
an empty source diff. Exact-byte output, timings and result are archived in
`companion-qualification-2026-11-09/stage7-ba9bf15/`.

## Companion qualification completed — 2026-11-10

M0–M5 implementation is qualified on unchanged source `608cfd3`: the technical
gate above, current native inspection and the full speed gate passed. Native
1440×900/960×640 client-size checks covered three/two topics, overflow/history,
Expand with one composer, wrapping/Unicode, both selection directions and an
exact native SelectAll/copy/paste of the complete 534-character projection.
Original and copied drafts survived restart unchanged. Three QA conversations,
six messages and zero QA model/tool calls were retained; both app runs and
the stopped fixture exited zero, with empty app stderr. The
[native result](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/companion-qualification-2026-11-09/native-paragraph-ba9bf15-2026-11-10/result.json)
indexes 17 byte-exact artifacts.

The release preflight passed at p50/p95/p99 6.1899/7.6257/8.1624 ms. The full
speed gate passed 20 A/A and 20 alternating A/B pairs, 82 samples and all eight
metrics in 3,916.8588 seconds. Its 80 complete composition observations retained
identical calls/checkpoints/correctness. The required final three-stream run
passed at p50/p95/p99 6.21/7.4188/8.8826 ms, preserving the 8.33/16.67 ms limits,
120 measured plus 20 warmup samples, 141 frames, 423 updates, 1440×900 and 164 Hz.
The [speed result](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/companion-qualification-2026-11-09/speed-ba9bf15-2026-11-10/result.json)
indexes 512 byte-exact artifacts. All 966 source files, 20 actual JSON inputs per
checkout and six executables stayed frozen through preflight and the gate,
with HEAD unchanged. Historical failures, including `2531a81`, remain unchanged.

These are offline orchestration and GPUI callback-interval results, without
real-provider latency/quality or direct compositor measurements. The paired
closed-dock command requested 1280×820 for both versions. Historical `3a2c973`
release fixes `initial_window_size()` at 1280×820 and ignores the benchmark
window-size variable; its 61 legacy idle reports do not prove observed viewport.
The existing `-AllowLegacyUi` compatibility path permits these reports. Native inspection
used one physical scale; IME, live-provider streaming and approval/submit were
not exercised in this latest pass, and pinned history retained its blocked-
connection notice. The [independent audit](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/companion-qualification-2026-11-09/speed-ba9bf15-2026-11-10/independent-audit.json)
passed without blocking findings: all eight metrics were recalculated, with
82-sample order, 80-observation parity, six executable identities and 966 source
files checked. Passing the median-delta/A/A-noise rule establishes neither
statistical significance nor universal speedup; transition tolerances are large
relative to measured deltas. No required qualification gate remains pending.
After explicit developer confirmation, integration, push and cleanup completed
on 2026-11-10. HARD-VC merge `3ac92826c6e5d23a83d50764e8e072f55a30736c` was
verified on `origin/main`; `608cfd3` remains the qualified source, with all 966
source hashes unchanged after integration. Both primary checkouts are on `main`;
the detached baseline worktree and the delivery's two local branches were
removed, and remote checks confirmed those branches were absent. Preexisting
branches and Cérebro user files were preserved. The
[integration receipt](https://github.com/Nathan-dOS/Ikore/blob/6f474c42a29441641abeb63ad987e34711a117f4/quality/companion-qualification-2026-11-09/integration-2026-11-10/receipt.json)
records both repository integration milestones and cleanup evidence.

## RustSec D-Bus dependency update — 2026-12-27

HVC-GPUI-011 (authorized by Nathan on 2026-12-27 for PR #127; allocated as
`HVC-GPUI-011` because `HVC-GPUI-010` was already assigned on 2026-11-09 to
the test-only DPI/layout-node patch) resolves `RUSTSEC-2026-0724`
(`zbus >= 6.9.0`) without adding any `cargo-audit` ignore entry.

In `third_party/gpui/Cargo.toml`, Linux/FreeBSD `oo7` (`0.5.0 -> 0.7.3`) and
`ashpd` (`0.11 -> 0.14.3`, `features = ["async-io", "file_chooser",
"open_uri", "settings"]`, `default-features = false`) were updated so `zbus`
locks at `6.9.0`. Because `zbus 6.9.0` requires `zruntime 0.2.5` and
`zocket 0.2.2` (`libc >= 0.2.191`), and `libc >= 0.2.190` removed `ENOATTR`
on Linux (breaking `xattr 0.2.3` via `gpui_http_client 0.2.2 ->
zed-async-tar 0.5.0-zed`), `gpui_http_client` was bumped from `0.2.2` to
`0.3.0` (Apache-2.0, crates.io). Minimal compile adaptations were applied in
`third_party/gpui/src/platform/linux/platform.rs` (`ashpd::Uri` and
`http_client::Url` file-path conversion) and `third_party/gpui/src/app.rs`
(removed `NullHttpClient::type_name`). `Cargo.lock` preserved `rustix 1.1.4`
and introduced zero extra `windows-sys` packages on Windows (only `bitflags
2.13.1 -> 2.13.2`, `libc 0.2.189 -> 0.2.191`, and `gpui_http_client 0.2.2 ->
0.3.0`, removing 27 unused transitive crates from the Windows graph).

Validation:

- `cargo-audit v0.23.0` against RustSec DB `a2b2d223`: exit `0`, `0`
  vulnerabilities, no ignores.
- Linux compilation on WSL Ubuntu (`rustc 1.98.0`): `cargo check --locked`
  passed with zero errors or warnings in `gpui` across `-p gpui --lib`,
  `-p ikore-ui --all-targets`, `-p ikore-app --bins`, and all headless crates.
- `scripts/audit-supply-chain.ps1` (Windows graph): `technicalPassed = true`
  across `553` resolved packages (`0` denied, `0` missing, `0` unapproved
  sources; all added/updated crates in `Cargo.lock` are MIT or Apache-2.0
  from crates.io).
- `scripts/check-gpui-structure.ps1`, `scripts/check-crate-boundaries.ps1`,
  `cargo fmt --all -- --check`, `rustfmt --edition 2024 --check` on the
  edited GPUI files, feature-isolation checks (`ikore-app --no-default-features`,
  `ikore-terminal --lib --no-default-features` `307/307`), and
  `scripts/test-tier.ps1 -Tier full` (`4,723/4,723` tests, `34` skipped, `2`
  external flaky tests repeated `2/2` in sequential `strict` mode, `7/7`
  doctests) all passed.

Disposition: **accepted for PR #127** (`feat/f28-camada-4-g4` →
`feat/f28-camada-4`). Binary distribution remains blocked under the policy
below.

## Distribuição

O executável release está tecnicamente operável, mas distribuição externa não
está autorizada. A política mantém o bloqueio jurídico associado ao issue Zed
#55470 até resolução upstream ou decisão jurídica explícita. Instalador e
assinatura de código também permanecem para a etapa final.
