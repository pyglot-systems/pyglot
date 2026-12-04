use runtime_artifact_consumer::evaluate_calculator;
use std::error::Error;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;

const MAX_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;
const USAGE: &str = "usage: runtime-artifact-consumer --artifact <path> --tokens <comma-separated tokens>\n\
NUMBER values use NUMBER:<digits>; punctuation and operators are terminal names;\n\
LEXERR as the final field simulates a token-source failure.";

fn argument_error(message: impl Into<String>) -> io::Error {
	io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn read_artifact(path: &PathBuf) -> io::Result<Vec<u8>> {
	// The runtime codec bounds artifacts at 64 MiB. Read at most one byte more
	// than that bound so a replaced/growing file cannot cause an unbounded load.
	let mut bytes = Vec::new();
	File::open(path)?.take(MAX_ARTIFACT_BYTES + 1).read_to_end(&mut bytes)?;
	if bytes.len() as u64 > MAX_ARTIFACT_BYTES {
		return Err(io::Error::new(io::ErrorKind::InvalidData, "runtime artifact exceeds 64 MiB"));
	}
	Ok(bytes)
}

fn run() -> Result<(), Box<dyn Error>> {
	let mut args = std::env::args_os().skip(1);
	let mut artifact = None;
	let mut token_spec = None;
	while let Some(argument) = args.next() {
		match argument.to_str() {
			Some("-h" | "--help") => {
				println!("{USAGE}");
				return Ok(());
			}
			Some("--artifact") => {
				artifact = Some(PathBuf::from(
					args.next().ok_or_else(|| argument_error("--artifact requires a path"))?,
				));
			}
			Some("--tokens") => {
				let value: OsString =
					args.next().ok_or_else(|| argument_error("--tokens requires a value"))?;
				token_spec =
					Some(value.into_string().map_err(|_| argument_error("--tokens must be valid UTF-8"))?);
			}
			_ => {
				return Err(
					argument_error(format!("unknown argument {:?}\n{USAGE}", argument.to_string_lossy()))
						.into(),
				);
			}
		}
	}
	let artifact = artifact.ok_or_else(|| argument_error(format!("missing --artifact\n{USAGE}")))?;
	let token_spec =
		token_spec.ok_or_else(|| argument_error(format!("missing --tokens\n{USAGE}")))?;
	let bytes = read_artifact(&artifact)?;
	let value = evaluate_calculator(&bytes, &token_spec)?;
	println!("accepted calculator value: {value}");
	Ok(())
}

fn main() {
	if let Err(error) = run() {
		eprintln!("{error}");
		std::process::exit(2);
	}
}
