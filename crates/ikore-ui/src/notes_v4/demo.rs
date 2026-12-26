//! The demonstration of Notes: the notes of the v4 prototype, in memory, with a Notes Scribe that
//! answers with fixed rules. Nothing is read or written, and no model is called. The content of
//! the notes stays in the developer's language, as in the real app (ADR-029).

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use gpui::Context;
use ikore_core::companion_notes::{
    CompanionNote, NoteFeature, NoteSource, NoteStatus, NoteTag, NoteTurn, NoteTurnKind,
    NoteVersion, NotesSnapshot,
};
use ikore_core::feature_forge::{TurnFailure, TurnFailureKind};

use super::{Op, content_lines};
use crate::app_model::AppModel;

const STRUCTURES: Duration = Duration::from_millis(1_700);
const REWRITES: Duration = Duration::from_millis(1_500);

/// The four projects of the prototype, and the eight more of the high volume.
const PROJECTS: [(&str, &str); 4] = [
    (crate::pipelines_v4::demo::PROJECT, "ikore"),
    ("proj-cerebro", "cerebro"),
    ("proj-store", "loja-api"),
    ("proj-financas", "financas"),
];
const MORE: [(&str, &str); 8] = [
    ("proj-portal", "portal"),
    ("proj-mobile", "mobile-app"),
    ("proj-infra", "infra"),
    ("proj-docs", "docs-site"),
    ("proj-billing", "billing"),
    ("proj-busca", "busca"),
    ("proj-auth", "auth-svc"),
    ("proj-etl", "etl"),
];

/// Today at 10:24, the clock of the prototype.
fn clock() -> DateTime<Utc> {
    let local = chrono::Local::now().date_naive();
    local
        .and_hms_opt(10, 24, 0)
        .and_then(|at| at.and_local_timezone(chrono::Local).earliest())
        .map_or_else(Utc::now, |at| at.with_timezone(&Utc))
}

fn at(now: DateTime<Utc>, days: i64, hour: u32, minute: u32) -> String {
    let day = now.with_timezone(&chrono::Local).date_naive() - TimeDelta::days(days);
    day.and_hms_opt(hour, minute, 0)
        .and_then(|at| at.and_local_timezone(chrono::Local).earliest())
        .map_or(now, |at| at.with_timezone(&Utc))
        .to_rfc3339()
}

struct Draft {
    id: &'static str,
    project: &'static str,
    days: i64,
    time: (u32, u32),
    voice: bool,
    new: bool,
    pinned: bool,
    archived: bool,
    title: &'static str,
    summary: &'static str,
    content: &'static [&'static str],
    tags: &'static [NoteTag],
    raw: &'static str,
    secrets: u32,
}

const DRAFT: Draft = Draft {
    id: "",
    project: crate::pipelines_v4::demo::PROJECT,
    days: 0,
    time: (9, 0),
    voice: false,
    new: false,
    pinned: false,
    archived: false,
    title: "",
    summary: "",
    content: &[],
    tags: &[],
    raw: "",
    secrets: 0,
};

const NOTES: [Draft; 14] = [
    Draft {
        id: "n1",
        voice: true,
        time: (10, 12),
        new: true,
        tags: &[NoteTag::UiUx],
        title: "O zoom do canvas pula quando solto o Ctrl",
        summary: "Ao soltar o Ctrl no meio do zoom, o canvas salta para o nível seguinte em vez \
                  de parar onde estava.",
        content: &[
            "Acontece com o trackpad e com a roda do mouse.",
            "O esperado é o zoom parar no nível em que estava quando o Ctrl foi solto.",
            "Pode estar ligado à animação do zoom em dois níveis.",
        ],
        raw: "o zoom do canvas pula quando eu solto o ctrl, parece que ele termina a animação pro \
              nível seguinte em vez de parar onde tava",
        ..DRAFT
    },
    Draft {
        id: "n2",
        time: (9, 48),
        new: true,
        tags: &[NoteTag::Performance],
        title: "A Pulsações demora para abrir com 600 execuções",
        summary: "No volume alto, a tela leva uns 2 segundos para aparecer, e o resto do app fica \
                  parado enquanto isso.",
        content: &[
            "Notei abrindo pelo trilho, vindo da Home.",
            "Talvez valha desenhar as raias aos poucos, as mais recentes primeiro.",
        ],
        raw: "pulsações demora uns 2s pra abrir quando tem umas 600 execuções. o app inteiro \
              trava nesse tempo. desenhar as raias aos poucos?",
        ..DRAFT
    },
    Draft {
        id: "n3",
        project: "proj-cerebro",
        time: (9, 15),
        new: true,
        tags: &[NoteTag::Docs, NoteTag::Workflow],
        title: "O Nuvem podia dizer quais notas leu",
        summary: "No fim do sky-chart, um resumo das notas que o Nuvem leu ajudaria a conferir o \
                  que mudou no Sky.",
        content: &[
            "Hoje é preciso abrir a Logs para saber.",
            "Uma lista curta, com o link de cada nota no Observatório, bastaria.",
        ],
        raw: "seria bom o nuvem dizer no final do sky-chart quais notas ele leu, hoje tenho que \
              ir na logs pra descobrir",
        ..DRAFT
    },
    Draft {
        id: "n4",
        voice: true,
        time: (8, 57),
        new: true,
        raw: "lembrar de olhar aquele negócio do token que o jaspe falou",
        ..DRAFT
    },
    Draft {
        id: "n5",
        project: "proj-store",
        days: 1,
        time: (18, 20),
        new: true,
        tags: &[NoteTag::Bug],
        title: "O checkout ainda chama a API v1",
        summary: "Duas chamadas do checkout usam a v1, que sai quando o contrato novo entrar.",
        content: &[
            "Achei lendo a pergunta do Coral na Implementação #14.",
            "Antes de mudar o contrato, trocar as duas chamadas.",
        ],
        raw: "checkout ainda chama a api v1 em dois lugares. trocar antes do contrato novo, senão \
              quebra",
        ..DRAFT
    },
    Draft {
        id: "n6",
        days: 1,
        time: (16, 2),
        tags: &[NoteTag::UiUx],
        title: "Mostrar a cota no botão do Companion",
        summary: "O botão do canto podia avisar quando a cota da conta do Companion estiver perto \
                  do fim.",
        content: &["Um ponto âmbar acima de 90% bastaria."],
        raw: "mostrar a cota no botão do companion, tipo um pontinho amarelo quando passar de 90%",
        ..DRAFT
    },
    Draft {
        id: "n7",
        voice: true,
        days: 1,
        time: (11, 30),
        tags: &[NoteTag::Workflow],
        title: "Aprovar de uma vez os checkpoints pequenos",
        summary: "Quando há vários checkpoints pequenos esperando, aprovar todos de uma vez \
                  economizaria tempo.",
        content: &[
            "Só para os pequenos, que se resolvem na Home.",
            "Com uma confirmação que lista o que vai ser aprovado.",
        ],
        raw: "queria aprovar todos os checkpoints pequenos de uma vez, com uma confirmação \
              listando tudo",
        ..DRAFT
    },
    Draft {
        id: "n8",
        days: 3,
        time: (15, 10),
        pinned: true,
        tags: &[NoteTag::Feature],
        title: "Comparar duas execuções lado a lado na Logs",
        summary: "Ver duas runs do mesmo agente lado a lado, alinhadas por passo, mostraria onde \
                  uma desviou da outra.",
        content: &[
            "Útil depois de uma mudança adotada na Learning.",
            "O diff fica alinhado por passo.",
        ],
        raw: "comparar duas execuções lado a lado na logs, alinhando os passos",
        ..DRAFT
    },
    Draft {
        id: "n9",
        project: "proj-cerebro",
        days: 4,
        time: (10, 40),
        tags: &[NoteTag::Performance, NoteTag::Docs],
        title: "O índice do Sky cresce rápido demais",
        summary: "O arquivo do Sky do cerebro passou de 300 MB em uma semana; vale ver o que \
                  entra nele.",
        content: &["Talvez as notas antigas do Observatório entrem duas vezes."],
        raw: "o sky do cerebro passou de 300mb em uma semana, ver o que tá entrando duas vezes",
        ..DRAFT
    },
    Draft {
        id: "n10",
        project: "proj-store",
        voice: true,
        days: 4,
        time: (17, 5),
        tags: &[NoteTag::Feature],
        title: "Versionar o contrato da API",
        summary: "O contrato da API precisa de versão, para a v1 e a v2 conviverem por um tempo.",
        content: &["A v1 sai só depois que o checkout trocar."],
        raw: "versionar o contrato da api pra v1 e v2 conviverem um tempo",
        ..DRAFT
    },
    Draft {
        id: "n11",
        days: 5,
        time: (14, 20),
        tags: &[NoteTag::Bug],
        secrets: 1,
        title: "O terminal gravado perde a cor depois de 10 mil linhas",
        summary: "Depois de umas 10 mil linhas, o terminal gravado passa a mostrar tudo em cinza.",
        content: &[
            "Aconteceu numa run longa do Ferro.",
            "As linhas antigas continuam com cor.",
        ],
        raw: "terminal gravado perde a cor depois de 10 mil linhas. rodei com GITHUB_TOKEN=\
              [REDACTED] e o ferro",
        ..DRAFT
    },
    Draft {
        id: "n12",
        days: 12,
        archived: true,
        tags: &[NoteTag::Other],
        title: "Testar o tema claro no monitor do escritório",
        summary: "Ver se o contraste do tema claro aguenta o monitor mais lavado do escritório.",
        raw: "testar o tema claro no monitor do escritório",
        ..DRAFT
    },
    Draft {
        id: "n13",
        project: "proj-financas",
        days: 15,
        time: (20, 10),
        tags: &[NoteTag::UiUx],
        title: "Os gráficos de gastos precisam de rótulo nos eixos",
        summary: "Sem o rótulo, não dá para saber se o eixo está em reais ou em porcentagem.",
        raw: "gráficos de gastos sem rótulo nos eixos, não sei se é real ou %",
        ..DRAFT
    },
    Draft {
        id: "n14",
        voice: true,
        days: 20,
        time: (8, 30),
        archived: true,
        tags: &[NoteTag::Workflow],
        title: "Revisar as notas toda segunda",
        summary: "Separar uns minutos na segunda de manhã para passar pelas notas da semana.",
        raw: "ritual de segunda: revisar as notas da semana",
        ..DRAFT
    },
];

fn note_of(draft: &Draft, now: DateTime<Utc>) -> CompanionNote {
    let failed = draft.title.is_empty();
    let created = at(now, draft.days, draft.time.0, draft.time.1);
    CompanionNote {
        id: draft.id.into(),
        project_id: draft.project.into(),
        revision: 2,
        status: if failed {
            NoteStatus::Failed
        } else {
            NoteStatus::Ready
        },
        source_type: if draft.voice {
            NoteSource::Voice
        } else {
            NoteSource::Text
        },
        raw_input: draft.raw.into(),
        raw_redactions: draft.secrets,
        title: (!failed).then(|| draft.title.into()),
        summary: (!failed).then(|| draft.summary.into()),
        content_markdown: (!failed).then(|| {
            draft
                .content
                .iter()
                .map(|line| format!("- {line}"))
                .collect::<Vec<_>>()
                .join("\n")
        }),
        tags: draft.tags.to_vec(),
        output_language: (!failed).then(|| "pt".into()),
        created_at: created.clone(),
        updated_at: created,
        is_new: draft.new,
        pinned: draft.pinned,
        archived: draft.archived,
    }
}

fn turn(note: &str, ordinal: u64, kind: NoteTurnKind, created: &str) -> NoteTurn {
    NoteTurn {
        id: format!("{note}:turn:{ordinal}"),
        note_id: note.into(),
        note_revision: ordinal,
        ordinal,
        kind,
        status: "completed".into(),
        user_message: None,
        user_redactions: 0,
        assistant_message: Some("Organizei a nota.".into()),
        failure: None,
        notices: Vec::new(),
        calls: 1,
        created_at: created.into(),
        previous: None,
        undone: false,
        execution_id: Some(format!("exec-{note}-{ordinal}")),
    }
}

/// The Scribe's turns of the demonstration notes.
fn histories(notes: &[CompanionNote]) -> HashMap<String, Vec<NoteTurn>> {
    notes
        .iter()
        .map(|note| {
            let mut first = turn(&note.id, 1, NoteTurnKind::Structure, &note.created_at);
            if note.status == NoteStatus::Failed {
                first.status = "failed".into();
                first.assistant_message = None;
                first.calls = 2;
                first.failure = Some(TurnFailure::new(
                    TurnFailureKind::ReplyUnreadable,
                    "The Notes Scribe's answer was rejected twice: the answer was not the \
                     expected JSON.",
                ));
            }
            let mut turns = vec![first];
            if note.id == "n8" {
                let mut refine = turn(&note.id, 2, NoteTurnKind::Refine, &note.created_at);
                refine.user_message =
                    Some("acrescente que o diff deve ficar alinhado por passo".into());
                refine.assistant_message =
                    Some("Acrescentei ao conteúdo o diff alinhado por passo.".into());
                turns.push(refine);
            }
            (note.id.clone(), turns)
        })
        .collect()
}

/// The high volume of the prototype: more than 170 notes over twelve projects.
fn more_notes(now: DateTime<Utc>) -> Vec<CompanionNote> {
    const TITLES: [(&str, &[NoteTag]); 10] = [
        (
            "O botão de % some no tema claro",
            &[NoteTag::UiUx, NoteTag::Bug],
        ),
        (
            "A busca da % podia lembrar o último filtro",
            &[NoteTag::UiUx, NoteTag::Workflow],
        ),
        ("A % fica lenta com muitas linhas", &[NoteTag::Performance]),
        ("Atalho para voltar à última %", &[NoteTag::Workflow]),
        (
            "Explicar no tooltip o que a % mostra",
            &[NoteTag::Docs, NoteTag::UiUx],
        ),
        ("Levar a % para um CSV", &[NoteTag::Feature]),
        ("A % não guarda a ordem das colunas", &[NoteTag::Bug]),
        (
            "Juntar a % com a tela vizinha",
            &[NoteTag::Feature, NoteTag::UiUx],
        ),
        ("O texto da % corta em telas pequenas", &[NoteTag::UiUx]),
        (
            "Medir quanto a % gasta de memória",
            &[NoteTag::Performance, NoteTag::Docs],
        ),
    ];
    const PLACES: [&str; 9] = [
        "Logs",
        "Pulsações",
        "Workspace",
        "Home",
        "Learning",
        "Forge",
        "Pipelines",
        "Companion",
        "Notes",
    ];
    // The generator of the prototype (mulberry32), so the volume reads the same.
    let mut seed: u32 = 4417;
    let mut random = move || {
        seed = seed.wrapping_add(0x6D2B_79F5);
        let mut t = seed;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    };
    let projects: Vec<&str> = PROJECTS
        .iter()
        .chain(MORE.iter())
        .map(|(id, _)| *id)
        .collect();
    let pick = |value: f64, len: usize| ((value * len as f64) as usize).min(len - 1);
    (0..196)
        .filter_map(|index| {
            let (title, tags) = TITLES[pick(random(), TITLES.len())];
            let place = PLACES[pick(random(), PLACES.len())];
            let days = (random().powf(1.6) * 70.0) as i64;
            let hour = 8 + (random() * 10.0) as u32;
            let created = at(now, days, hour, (random() * 59.0) as u32);
            let (project, voice, new, pinned, archived) = (
                projects[pick(random(), projects.len())],
                random() < 0.35,
                days < 6 && random() < 0.3,
                random() < 0.02,
                random() < 0.12,
            );
            // Nothing newer than the notes of the example.
            if days == 0 && hour >= 9 {
                return None;
            }
            let title = title.replace('%', place);
            let mut lowered = title.clone();
            if let Some(first) = lowered.chars().next() {
                lowered.replace_range(..first.len_utf8(), &first.to_lowercase().to_string());
            }
            Some(CompanionNote {
                id: format!("g{index}"),
                project_id: project.into(),
                revision: 2,
                status: NoteStatus::Ready,
                source_type: if voice {
                    NoteSource::Voice
                } else {
                    NoteSource::Text
                },
                raw_input: title.to_lowercase(),
                raw_redactions: 0,
                title: Some(title.clone()),
                summary: Some(format!("Anotado ao usar a {place}: {lowered}.")),
                content_markdown: Some("- Visto ao usar o app.".into()),
                tags: tags.to_vec(),
                output_language: Some("pt".into()),
                created_at: created.clone(),
                updated_at: created,
                is_new: new && !archived,
                pinned: pinned && !archived,
                archived: archived && !new,
            })
        })
        .collect()
}

fn newest_first(notes: &mut [CompanionNote]) {
    notes.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
}

impl AppModel {
    /// The notes of the prototype on screen, with the four projects, or twelve with `large`.
    pub(crate) fn seed_notes_demo(&mut self, large: bool, cx: &mut Context<Self>) {
        let now = clock();
        let template = self.projects_sidebar.projects.clone();
        let wanted = PROJECTS
            .iter()
            .chain(MORE.iter().filter(|_| large))
            .collect::<Vec<_>>();
        if let Some(first) = template.first() {
            self.projects_sidebar.projects = wanted
                .iter()
                .map(|(id, name)| {
                    let mut entry = template
                        .iter()
                        .find(|entry| entry.project.id == *id)
                        .cloned()
                        .unwrap_or_else(|| {
                            let mut entry = first.clone();
                            entry.sessions.clear();
                            entry
                        });
                    entry.project.id = (*id).to_owned();
                    entry.project.name = (*name).to_owned();
                    entry.project.workspace_path = format!("C:/Dev/{name}");
                    entry
                })
                .collect();
        }
        let mut notes: Vec<CompanionNote> = NOTES.iter().map(|d| note_of(d, now)).collect();
        if large {
            notes.extend(more_notes(now));
        }
        newest_first(&mut notes);
        let features = HashMap::from([(
            "n10".to_owned(),
            NoteFeature {
                feature_id: "feature-api-contract".into(),
                title: "Contrato da API v2".into(),
            },
        )]);
        self.notes.demo = true;
        self.notes.fixed_now = Some(now);
        self.notes.demo_history = histories(&notes);
        let snapshot = NotesSnapshot {
            notes,
            running: HashMap::new(),
            truncated: false,
            features,
        };
        self.notes.loaded = false;
        self.take_notes(snapshot, cx);
        cx.notify();
    }
}

fn scribe_model() -> Option<String> {
    Some("haiku".into())
}

/// What the developer asks of a note, on the copy in memory.
pub(crate) fn carry_out(model: &mut AppModel, op: Op, cx: &mut Context<AppModel>) {
    match op {
        Op::Read => {}
        Op::Capture { project, text } => {
            capture(model, project, text, NoteSource::Text, cx);
        }
        Op::Refine { note, message } => refine(model, &note, message, cx),
        Op::Retry(id) => {
            change(model, cx, |snapshot| {
                snapshot.running.insert(id.clone(), format!("{id}:retry"));
                edit(snapshot, &id, |note| note.status = NoteStatus::Structuring);
            });
            later(cx, STRUCTURES, move |model, cx| structure(model, &id, cx));
        }
        Op::Seen(id) => change(model, cx, |snapshot| {
            edit(snapshot, &id, |note| note.is_new = false);
        }),
        Op::Pin(id, pinned) => change(model, cx, |snapshot| {
            edit(snapshot, &id, |note| {
                note.pinned = pinned;
                note.archived &= !pinned;
                note.is_new = false;
            });
        }),
        Op::Archive(id, archived) => change(model, cx, |snapshot| {
            edit(snapshot, &id, |note| {
                note.archived = archived;
                note.pinned &= !archived;
                note.is_new = false;
            });
        }),
        Op::Undo(id) => undo(model, &id, cx),
        Op::Delete(id) => {
            model.notes.demo_history.remove(&id);
            change(model, cx, |snapshot| {
                snapshot.notes.retain(|note| note.id != id);
                snapshot.features.remove(&id);
            });
        }
    }
    read_shown(model, cx);
}

fn read_shown(model: &mut AppModel, cx: &mut Context<AppModel>) {
    let shown = model.notes.shown().map(|note| note.id.clone());
    let history = shown
        .as_ref()
        .and_then(|id| model.notes.demo_history.get(id).cloned())
        .unwrap_or_default();
    model.take_history(shown, history, scribe_model(), cx);
    cx.notify();
}

fn change(model: &mut AppModel, cx: &mut Context<AppModel>, act: impl FnOnce(&mut NotesSnapshot)) {
    let mut snapshot = model.notes.snapshot.clone();
    act(&mut snapshot);
    model.take_notes(snapshot, cx);
    cx.notify();
}

fn edit(snapshot: &mut NotesSnapshot, id: &str, act: impl FnOnce(&mut CompanionNote)) {
    if let Some(note) = snapshot.notes.iter_mut().find(|note| note.id == id) {
        act(note);
    }
}

fn later(
    cx: &mut Context<AppModel>,
    wait: Duration,
    act: impl FnOnce(&mut AppModel, &mut Context<AppModel>) + 'static,
) {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(wait).await;
        this.update(cx, |model, cx| {
            if model.notes.demo {
                act(model, cx);
                read_shown(model, cx);
            }
        })
        .ok();
    })
    .detach();
}

/// A capture, typed or spoken: in right away, organized a moment later.
pub(crate) fn capture(
    model: &mut AppModel,
    project: String,
    text: String,
    source: NoteSource,
    cx: &mut Context<AppModel>,
) -> String {
    let redacted = ikore_core::secret_redactor::redact_secrets(&text)
        .map(|r| (r.text, r.count as u32))
        .unwrap_or((text, 0));
    let id = format!("c{}", model.notes.snapshot.notes.len() + 1);
    let created = model.notes.now().to_rfc3339();
    let note = CompanionNote {
        id: id.clone(),
        project_id: project,
        revision: 1,
        status: NoteStatus::Structuring,
        source_type: source,
        raw_input: redacted.0.trim().to_owned(),
        raw_redactions: redacted.1,
        title: None,
        summary: None,
        content_markdown: None,
        tags: Vec::new(),
        output_language: None,
        created_at: created.clone(),
        updated_at: created,
        is_new: true,
        pinned: false,
        archived: false,
    };
    let secrets = note.raw_redactions as usize;
    change(model, cx, |snapshot| {
        snapshot.running.insert(id.clone(), format!("{id}:turn:1"));
        snapshot.notes.insert(0, note);
    });
    model.notes.capture.update(cx, |input, cx| input.clear(cx));
    model.arrived_on_wall(&id, cx);
    if secrets > 0 {
        let words = super::count(
            secrets,
            "value that looked like a secret was",
            "values that looked like secrets were",
        );
        model.push_header_notice(
            crate::session::HeaderNoticeKind::Notice,
            format!("{words} removed before the note was saved."),
            cx,
        );
    }
    let done = id.clone();
    later(cx, STRUCTURES, move |model, cx| structure(model, &done, cx));
    id
}

/// Fixed rules in place of the Scribe: the first sentence is the title.
fn structure(model: &mut AppModel, id: &str, cx: &mut Context<AppModel>) {
    let Some(note) = model.notes.note(id) else {
        return;
    };
    let raw = note.raw_input.clone();
    let sentences: Vec<String> = raw
        .split_terminator(['.', '!', '?', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let capital = |text: &str| {
        let mut chars = text.chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().collect::<String>() + chars.as_str()
        })
    };
    let title: String = capital(sentences.first().map_or(raw.as_str(), String::as_str))
        .chars()
        .take(72)
        .collect();
    let lower = raw.to_lowercase();
    let mut tags = Vec::new();
    for (words, tag) in [
        (
            &["erro", "quebr", "pula", "sumiu", "falha"][..],
            NoteTag::Bug,
        ),
        (&["lent", "demor", "memória"][..], NoteTag::Performance),
        (
            &["atalho", "fluxo", "de uma vez", "revisar"][..],
            NoteTag::Workflow,
        ),
        (
            &["seria bom", "queria", "podia", "ideia"][..],
            NoteTag::Feature,
        ),
        (
            &["zoom", "tela", "botão", "tema", "painel"][..],
            NoteTag::UiUx,
        ),
    ] {
        if tags.len() < 3 && words.iter().any(|word| lower.contains(word)) {
            tags.push(tag);
        }
    }
    if tags.is_empty() {
        tags.push(NoteTag::Other);
    }
    let content = sentences
        .iter()
        .skip(1)
        .take(3)
        .map(|line| format!("- {}.", capital(line)))
        .collect::<Vec<_>>()
        .join("\n");
    let summary = format!("{title}.");
    let created = model.notes.now().to_rfc3339();
    let mut first = turn(id, 1, NoteTurnKind::Structure, &created);
    first.note_revision = 1;
    model.notes.demo_history.insert(id.to_owned(), vec![first]);
    change(model, cx, |snapshot| {
        snapshot.running.remove(id);
        edit(snapshot, id, |note| {
            note.status = NoteStatus::Ready;
            note.revision += 1;
            note.title = Some(title);
            note.summary = Some(summary);
            note.content_markdown = Some(if content.is_empty() {
                "- Anotado agora.".into()
            } else {
                content
            });
            note.tags = tags;
            note.output_language = Some("pt".into());
        });
    });
}

/// The same as [`refine`] without the wait, for the captures.
pub(crate) fn refine_now(
    model: &mut AppModel,
    id: &str,
    message: &str,
    cx: &mut Context<AppModel>,
) {
    refine(model, id, message.to_owned(), cx);
    if let Some(turn) = model.notes.snapshot.running.get(id).cloned() {
        rewrite(model, id, &turn, message, cx);
        read_shown(model, cx);
    }
}

fn refine(model: &mut AppModel, id: &str, message: String, cx: &mut Context<AppModel>) {
    let Some(note) = model.notes.note(id) else {
        return;
    };
    let revision = note.revision;
    let created = model.notes.now().to_rfc3339();
    let turns = model.notes.demo_history.entry(id.to_owned()).or_default();
    let mut adjust = turn(id, turns.len() as u64 + 1, NoteTurnKind::Refine, &created);
    adjust.note_revision = revision;
    adjust.status = "running".into();
    adjust.user_message = Some(message.clone());
    adjust.assistant_message = None;
    let turn_id = adjust.id.clone();
    turns.push(adjust);
    change(model, cx, |snapshot| {
        snapshot.running.insert(id.to_owned(), turn_id.clone());
    });
    model.notes.refine.update(cx, |input, cx| input.clear(cx));
    let id = id.to_owned();
    later(cx, REWRITES, move |model, cx| {
        // The captures do not wait for it.
        if model.notes.running_turn(&id) == Some(&turn_id) {
            rewrite(model, &id, &turn_id, &message, cx);
        }
    });
}

fn rewrite(
    model: &mut AppModel,
    id: &str,
    turn_id: &str,
    message: &str,
    cx: &mut Context<AppModel>,
) {
    let Some(note) = model.notes.note(id).cloned() else {
        return;
    };
    let before = NoteVersion {
        title: note.title.clone().unwrap_or_default(),
        summary: note.summary.clone().unwrap_or_default(),
        content_markdown: note.content_markdown.clone().unwrap_or_default(),
        tags: note.tags.clone(),
        output_language: note.output_language.clone().unwrap_or_else(|| "pt".into()),
    };
    let mut lines = content_lines(&before.content_markdown);
    let mut after = before.clone();
    let lower = message.to_lowercase();
    let reply = if id == "n1" && lower.contains("scroll") {
        after.summary = "Ao soltar o Ctrl no meio do zoom ou do scroll, o canvas salta para o \
                         nível seguinte em vez de parar onde estava."
            .into();
        lines.push("O scroll com o Ctrl apertado também salta, pelo mesmo motivo.".into());
        "Juntei o scroll ao problema do zoom: o resumo cita os dois, e um tópico novo explica."
    } else if lower.contains("shorter") || lower.contains("curt") {
        after.summary = after
            .summary
            .split([',', ';'])
            .next()
            .unwrap_or_default()
            .trim_end_matches('.')
            .to_owned()
            + ".";
        lines.truncate(1);
        "Deixei a nota mais curta: o resumo enxuto e um tópico só."
    } else if lower.contains("tag") || lower.contains("marque") {
        let tag = if lower.contains("performance") {
            NoteTag::Performance
        } else {
            NoteTag::Bug
        };
        after.tags.retain(|t| *t != NoteTag::Other);
        if !after.tags.contains(&tag) && after.tags.len() < 3 {
            after.tags.push(tag);
        }
        "Ajustei as etiquetas."
    } else {
        lines.push(format!("{}.", message.trim().trim_end_matches('.')));
        "Acrescentei ao conteúdo, como um tópico novo."
    };
    after.content_markdown = lines
        .iter()
        .map(|line| format!("- {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(turns) = model.notes.demo_history.get_mut(id)
        && let Some(done) = turns.iter_mut().find(|t| t.id == turn_id)
    {
        done.status = "completed".into();
        done.assistant_message = Some(reply.into());
        done.previous = Some(before);
    }
    change(model, cx, |snapshot| {
        snapshot.running.remove(id);
        edit(snapshot, id, |note| {
            note.revision += 1;
            note.title = Some(after.title);
            note.summary = Some(after.summary);
            note.content_markdown = Some(after.content_markdown);
            note.tags = after.tags;
        });
    });
}

fn undo(model: &mut AppModel, id: &str, cx: &mut Context<AppModel>) {
    let Some(last) = model
        .notes
        .demo_history
        .get_mut(id)
        .and_then(|turns| {
            turns
                .iter_mut()
                .rev()
                .find(|t| t.kind == NoteTurnKind::Refine && t.status == "completed")
        })
        .filter(|t| !t.undone)
    else {
        return;
    };
    let Some(previous) = last.previous.clone() else {
        return;
    };
    last.undone = true;
    change(model, cx, |snapshot| {
        edit(snapshot, id, |note| {
            note.revision += 1;
            note.title = Some(previous.title);
            note.summary = Some(previous.summary);
            note.content_markdown = Some(previous.content_markdown);
            note.tags = previous.tags;
        });
    });
}
