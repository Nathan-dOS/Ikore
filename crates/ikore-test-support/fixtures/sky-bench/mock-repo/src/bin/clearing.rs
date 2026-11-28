use parcel_clearinghouse::exchange::publish;
use std::collections::BTreeMap;
use std::io::{self, Read};

fn main() -> std::process::ExitCode {
    let mut input = String::new();
    if let Err(error) = io::stdin().read_to_string(&mut input) {
        eprintln!("could not read the clearing terminal: {error}");
        return std::process::ExitCode::FAILURE;
    }
    match publish(&input, &BTreeMap::new()) {
        Ok(results) => {
            for (key, value) in results {
                println!("{key}={value}");
            }
            std::process::ExitCode::SUCCESS
        }
        Err(fault) => {
            eprintln!("{fault}");
            std::process::ExitCode::FAILURE
        }
    }
}
