use runtime_artifact_consumer::{evaluate_calculator, evaluate_calculator_source};
use std::error::Error;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;

const MAX_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;
const USAGE: &str = "usage: runtime-artifact-consumer --artifact <path> (--tokens <comma-separated tokens>\n\
      | --scanner-artifact <path> --source <calculator expression>)\n\
NUMBER values use NUMBER:<digits>; punctuation and operators are terminal names;\n\
LEXERR as the final field simulates a token-source failure.\n\
With --scanner-artifact and --source, the input is tokenized by deployed scanner tables\n\
instead of being supplied pre-tokenized; no generator code is involved either way.";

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
	let mut scanner_artifact = None;
	let mut source = None;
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
			Some("--scanner-artifact") => {
				scanner_artifact = Some(PathBuf::from(
					args.next().ok_or_else(|| argument_error("--scanner-artifact requires a path"))?,
				));
			}
			Some("--source") => {
				let value: OsString =
					args.next().ok_or_else(|| argument_error("--source requires a value"))?;
				source =
					Some(value.into_string().map_err(|_| argument_error("--source must be valid UTF-8"))?);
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
	if token_spec.is_some() == source.is_some() {
		return Err(
			argument_error(format!("exactly one of --tokens and --source is required\n{USAGE}")).into(),
		);
	}
	let bytes = read_artifact(&artifact)?;
	// The two routes differ only in where tokens come from: a pretokenized CLI payload, or
	// source text tokenized by a second decoded artifact.
	let value = match (token_spec, source) {
		(Some(token_spec), None) => evaluate_calculator(&bytes, &token_spec)?,
		(None, Some(source)) => {
			let scanner_artifact = scanner_artifact
				.ok_or_else(|| argument_error(format!("--source requires --scanner-artifact\n{USAGE}")))?;
			evaluate_calculator_source(&bytes, &read_artifact(&scanner_artifact)?, &source)?
		}
		_ => unreachable!("exactly one input route is required"),
	};
	println!("accepted calculator value: {value}");
	Ok(())
}

fn main() {
	if let Err(error) = run() {
		eprintln!("{error}");
		std::process::exit(2);
	}
}
