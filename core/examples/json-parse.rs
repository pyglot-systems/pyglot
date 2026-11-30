use std::io::{self, Read};
use std::process::ExitCode;

use pyglot::json::parse;

fn main() -> ExitCode {
	let mut source = String::new();
	if let Err(error) = io::stdin().read_to_string(&mut source) {
		eprintln!("could not read JSON input: {error}");
		return ExitCode::FAILURE;
	}

	match parse(&source) {
		Ok(value) => {
			println!("{value:#?}");
			ExitCode::SUCCESS
		}
		Err(error) => {
			eprintln!("JSON parse failed: {error:#?}");
			ExitCode::FAILURE
		}
	}
}
