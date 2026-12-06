//! Run through scripts/sky-baseline.ps1 to include the child process working set.
//! Legacy baseline phases remain pinned on the pre-4i baseline tag (D-L2-1, 4-Q116).
use ikore_test_support::sky_bench::{self as bench, Corpus, Result, experiments};
use std::{env, fs, path::Path};
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if let [command, config, directory] = args.as_slice()
        && command == "generate-scale"
    {
        let config: bench::scale::Scale = serde_yaml::from_slice(&fs::read(config)?)?;
        let directory = empty_destination(directory)?;
        return config.generate()?.render(directory);
    }
    let [phase, out] = args.as_slice() else {
        return Err("expected a measurement and output file, generate <empty-directory>, or generate-scale <config.yaml> <empty-directory>".into());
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
        // Layer 5 injects the real model and pairs these rows with the tagged legacy baseline.
        "sky-search" => bench::search::run_deterministic(&corpus, 1)?,
        _ => return Err("unknown measurement".into()),
    };
    let output = serde_json::json!({"phase":phase,"manifest_sha256":manifest,"results":raw});
    let path = Path::new(out);
    let bytes = if phase == "paired-corpus-diagnosis" {
        serde_json::to_vec_pretty(&output)?
    } else {
        serde_json::to_vec(&output)?
    };
    fs::write(path, bytes)?;
    Ok(())
}

fn empty_destination(directory: &str) -> Result<&Path> {
    let path = Path::new(directory);
    fs::create_dir_all(path)?;
    if fs::read_dir(path)?.next().is_some() {
        return Err("generation requires an empty destination".into());
    }
    Ok(path)
}
