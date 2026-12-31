//! Run the same benchmark as the GUI, returning machine-readable results.
use serde_json::json;

fn main() {
    let mut args = std::env::args().skip(1);
    let request = json!({
        "operation":"benchmark", "sizeMiB":args.next().map_or(16, |n| n.parse::<u32>().expect("MiB")),
        "profile":args.next().unwrap_or("mixed".into()),
        "backend":args.next().unwrap_or("all".into()),
        "format":args.next().unwrap_or("all".into())
    });
    println!("{}", antares_core::archive::run_json(&request.to_string()));
}
