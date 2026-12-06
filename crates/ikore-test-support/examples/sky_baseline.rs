//! Run through scripts/sky-baseline.ps1 to include the child process working set.
use ikore_test_support::sky_bench::{self as bench, Corpus, Result, experiments, legacy};
use std::{env, fs, path::Path};
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if let [command, input, output] = args.as_slice()
        && command == "replay-files"
    {
        return legacy::replay::file_hits(&Corpus::load()?, Path::new(input), Path::new(output));
    }
    if let [command, config, directory] = args.as_slice()
        && command == "generate-scale"
    {
        let config: bench::scale::Scale = serde_yaml::from_slice(&fs::read(config)?)?;
        let directory = empty_destination(directory)?;
        return config.generate()?.render(directory);
    }
    if args.first().map(String::as_str) == Some("serve") {
        let scale_n: Option<usize> = match &args[1..] {
            [] => None,
            [flag, n] if flag == "--scale" => Some(n.parse()?),
            _ => return Err("usage: sky_baseline serve [--scale <N>]".into()),
        };
        let corpus = if let Some(n) = scale_n {
            let configs: Vec<bench::scale::Scale> = bench::data("scale.yaml")?;
            let config = configs
                .iter()
                .find(|c| c.notes == n)
                .ok_or("unknown scale")?;
            config.generate()?
        } else {
            Corpus::load()?
        };
        return legacy::serve(&corpus, scale_n);
    }
    if let [command, feature, out] = args.as_slice()
        && command == "pulsation-task"
    {
        let manifest = bench::manifest()?;
        let corpus = Corpus::load()?;
        let raw = legacy::pulsation_one(&corpus, feature)?;
        let output = serde_json::json!({"phase":"pulsation-task","feature":feature,"manifest_sha256":manifest,"results":raw});
        fs::write(Path::new(out), serde_json::to_vec(&output)?)?;
        return Ok(());
    }
    let [phase, out] = args.as_slice() else {
        return Err("expected a measurement and output file, serve [--scale <N>], pulsation-task <feature> <out>, generate <empty-directory>, or generate-scale <config.yaml> <empty-directory>".into());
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
        "retrieval" => legacy::run(&corpus, None)?,
        "serve-equivalence" => legacy::batch_equivalence_sample(&corpus)?,
        "legacy-graph-cost" => bench::diagnosis::run_legacy_graph_cost(&corpus)?,
        "retrieval-ablation" => legacy::run_ablation(&corpus)?,
        // The Sky search with the deterministic provider, with and without each ablation.
        // Layer 5 injects the real model and pairs these rows with the legacy phases.
        "sky-search" => bench::search::run_deterministic(&corpus, 1)?,
        "mutations" => legacy::mutations(&corpus)?,
        "pulsations" | "live" => legacy::pulsations(&corpus, phase == "live")?,
        scale_off if scale_off.starts_with("scale-") && scale_off.ends_with("-off") => {
            let n: usize = scale_off["scale-".len()..scale_off.len() - "-off".len()].parse()?;
            let configs: Vec<bench::scale::Scale> = bench::data("scale.yaml")?;
            let config = configs
                .iter()
                .find(|c| c.notes == n)
                .ok_or("unknown scale")?;
            legacy::run_scale_off(&config.generate()?, n)?
        }
        scale if scale.starts_with("scale-") => {
            let n: usize = scale[6..].parse()?;
            let configs: Vec<bench::scale::Scale> = bench::data("scale.yaml")?;
            let config = configs
                .iter()
                .find(|c| c.notes == n)
                .ok_or("unknown scale")?;
            legacy::run(&config.generate()?, Some(n))?
        }
        _ => return Err("unknown measurement".into()),
    };
    let output = serde_json::json!({"phase":phase,"manifest_sha256":manifest,"results":raw});
    let path = Path::new(out);
    fs::write(path, serde_json::to_vec(&output)?)?;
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
