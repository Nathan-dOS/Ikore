//! Run through scripts/sky-baseline.ps1 to include the child process working set.
//! Legacy baseline phases remain pinned on the pre-4i baseline tag (D-L2-1, 4-Q116).
use ikore_sky::search::SearchConfig;
use ikore_test_support::sky_bench::{
    self as bench, Corpus, Result, experiments,
    search::{EmbeddingSetup, SkyBuild, SkySearch},
};
use std::{env, fs, io, path::Path};

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if let [command, config, directory] = args.as_slice()
        && command == "generate-scale"
    {
        let config: bench::scale::Scale = serde_yaml::from_slice(&fs::read(config)?)?;
        let directory = empty_destination(directory)?;
        return config.generate()?.render(directory);
    }
    if args.first().map(String::as_str) == Some("sky-serve") {
        return run_sky_serve(&args[1..]);
    }
    if let [command, feature, out] = args.as_slice()
        && command == "sky-pulsation-task"
    {
        let manifest = bench::manifest()?;
        let corpus = Corpus::load()?;
        let raw = bench::layer5::run_sky_pulsation_feature(&corpus, feature)?;
        let output = serde_json::json!({
            "phase": "sky-pulsation-task",
            "feature": feature,
            "manifest_sha256": manifest,
            "results": raw
        });
        fs::write(Path::new(out), serde_json::to_vec_pretty(&output)?)?;
        return Ok(());
    }
    let [phase, out] = args.as_slice() else {
        return Err("expected a measurement and output file, sky-serve [--config <path>] [--scale <N>], generate <empty-directory>, or generate-scale <config.yaml> <empty-directory>".into());
    };
    let manifest = bench::manifest()?;
    let corpus = Corpus::load()?;
    if phase == "generate" {
        let directory = empty_destination(out)?;
        bench::materialize(directory)?;
        corpus.render(directory)?;
        return corpus.validate(directory);
    }
    let raw = match phase.as_str() {
        "sqlite" => experiments::database::run()?,
        "e7" => tokio::runtime::Runtime::new()?.block_on(experiments::e7(&corpus))?,
        "paired-corpus-diagnosis" => {
            let root = tempfile::tempdir()?;
            bench::materialize(root.path())?;
            let paired = corpus.prepare_paired(root.path())?;
            paired.diagnosis_value(&manifest)
        }
        // The Sky search with the deterministic provider, with and without each ablation.
        "sky-search" => bench::search::run_deterministic(&corpus, 1)?,
        // Real Ollama ablations over the paired corpus (4-Q45, 5-Q2).
        "sky-ablations-real" => {
            let setup = EmbeddingSetup::ollama_pinned()?;
            let mut mode = ready_sky(SkySearch::prepare_frozen(&corpus, setup)?)?;
            mode.run_ablations(&corpus)?
        }
        // Separate BM25 degraded record (5-Q2).
        "sky-degraded-bm25" => {
            let setup = EmbeddingSetup::deterministic();
            let mut mode = ready_sky(SkySearch::prepare_frozen(&corpus, setup)?)?;
            mode.run_degraded_bm25(&corpus)?
        }
        // Calibration (5-Q6) + experimental Lines (5-Q7) with real Ollama.
        "sky-calibrate" => {
            let setup = EmbeddingSetup::ollama_pinned()?;
            let raw_trials = Path::new("target/sky-layer5/calibration-trials.json");
            bench::layer5::run_calibration_and_lines(&corpus, setup, raw_trials, true)?
        }
        // Refusal curve sweep for absolute_cosine.nomic without changing params.rs (5-Q25).
        "sky-refusal-curve" => {
            let setup = EmbeddingSetup::ollama_pinned()?;
            bench::layer5::run_refusal_curve(&corpus, setup)?
        }
        // Coordinate robustness mutations (5-Q9, C40).
        "sky-mutations" => bench::layer5::run_mutations(&corpus)?,
        // Real Ollama scale measurements N=100, 1000, 10000 + open rebuild timing (5-Q10, 5-Q12(5)).
        "sky-scale" => bench::layer5::run_scale_real(load_search_config()?, &[100, 1_000, 10_000])?,
        "sky-scale-100" => bench::layer5::run_scale_real(load_search_config()?, &[100])?,
        "sky-scale-1000" => bench::layer5::run_scale_real(load_search_config()?, &[1_000])?,
        "sky-scale-10000" => bench::layer5::run_scale_real(load_search_config()?, &[10_000])?,
        _ => return Err("unknown measurement".into()),
    };
    let output = serde_json::json!({"phase":phase,"manifest_sha256":manifest,"results":raw});
    let path = Path::new(out);
    let bytes = if matches!(
        phase.as_str(),
        "paired-corpus-diagnosis"
            | "sky-ablations-real"
            | "sky-degraded-bm25"
            | "sky-calibrate"
            | "sky-refusal-curve"
            | "sky-mutations"
            | "sky-scale"
            | "sky-scale-100"
            | "sky-scale-1000"
            | "sky-scale-10000"
    ) {
        serde_json::to_vec_pretty(&output)?
    } else {
        serde_json::to_vec(&output)?
    };
    fs::write(path, bytes)?;
    Ok(())
}

fn load_search_config() -> Result<SearchConfig> {
    match env::var("IKORE_SKY_CONFIG_PATH").ok() {
        Some(p) => Ok(serde_json::from_slice(&fs::read(p)?)?),
        None => Ok(ikore_sky::search::default_search_config()),
    }
}

fn ready_sky(build: SkyBuild) -> Result<Box<SkySearch>> {
    match build {
        SkyBuild::Ready(mode) => Ok(mode),
        SkyBuild::Blocked(blocked) => {
            Err(format!("Sky corpus unexpectedly blocked: {:?}", blocked.blocked_by).into())
        }
    }
}

fn run_sky_serve(args: &[String]) -> Result<()> {
    let mut config_path: Option<String> = None;
    let mut scale_n: Option<usize> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                i += 1;
                config_path = Some(args.get(i).ok_or("--config requires a path")?.clone());
            }
            "--scale" => {
                i += 1;
                scale_n = Some(
                    args.get(i)
                        .ok_or("--scale requires a note count")?
                        .parse()?,
                );
            }
            other => return Err(format!("unknown sky-serve flag: {other}").into()),
        }
        i += 1;
    }

    let setup = EmbeddingSetup::ollama_pinned()?;
    let (corpus, mut mode) = if let Some(n) = scale_n {
        let configs: Vec<bench::scale::Scale> = bench::data("scale.yaml")?;
        let cfg = configs
            .iter()
            .find(|c| c.notes == n)
            .ok_or("unknown scale")?;
        let generated = cfg.generate()?;
        let root = tempfile::tempdir()?;
        let mode = ready_sky(SkySearch::prepare_in(root, &generated, setup)?)?;
        (generated, mode)
    } else {
        let corpus = Corpus::load()?;
        let mode = ready_sky(SkySearch::prepare_frozen(&corpus, setup)?)?;
        (corpus, mode)
    };

    if let Some(path) = config_path {
        let custom: SearchConfig = serde_json::from_slice(&fs::read(path)?)?;
        mode.set_config(custom);
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    mode.serve_jsonl(&corpus, stdin.lock(), stdout.lock())
}

fn empty_destination(directory: &str) -> Result<&Path> {
    let path = Path::new(directory);
    fs::create_dir_all(path)?;
    if fs::read_dir(path)?.next().is_some() {
        return Err("generation requires an empty destination".into());
    }
    Ok(path)
}
