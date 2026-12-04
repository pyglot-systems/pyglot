use std::{
	collections::hash_map::DefaultHasher,
	hash::{Hash, Hasher},
	path::{Path, PathBuf},
	process::Command,
	time::{SystemTime, UNIX_EPOCH},
};

fn read(path: &str) -> String {
	std::fs::read_to_string(path).map_or_else(|_| "unavailable".into(), |text| text.trim().into())
}

fn command(program: &str, args: &[&str]) -> String {
	Command::new(program)
		.args(args)
		.output()
		.ok()
		.filter(|output| output.status.success())
		.map_or_else(
			|| "unavailable".into(),
			|output| String::from_utf8_lossy(&output.stdout).trim().into(),
		)
}

fn command_in(root: &Path, program: &str, args: &[&str]) -> String {
	Command::new(program)
		.current_dir(root)
		.args(args)
		.output()
		.ok()
		.filter(|output| output.status.success())
		.map_or_else(
			|| "unavailable".into(),
			|output| String::from_utf8_lossy(&output.stdout).trim().into(),
		)
}

fn workspace_root() -> PathBuf {
	let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
	manifest
		.ancestors()
		.find(|ancestor| ancestor.join(".jj").exists())
		.map(Path::to_path_buf)
		.unwrap_or(manifest)
}

fn cpu_model() -> String {
	std::fs::read_to_string("/proc/cpuinfo")
		.ok()
		.and_then(|contents| {
			contents
				.lines()
				.find(|line| line.starts_with("model name") || line.starts_with("Hardware"))
				.map(|line| line.split_once(':').map_or(line, |(_, value)| value.trim()))
				.map(str::to_owned)
		})
		.unwrap_or_else(|| "unavailable".into())
}

fn lockfile_identity(root: &Path) -> String {
	let Ok(contents) = std::fs::read(root.join("Cargo.lock")) else { return "unavailable".into() };
	let mut hasher = DefaultHasher::new();
	contents.hash(&mut hasher);
	format!("{:016x}", hasher.finish())
}

fn cpu_topology() -> String {
	let Ok(entries) = std::fs::read_dir("/sys/devices/system/cpu") else {
		return "unavailable".into();
	};
	let mut cpus: Vec<_> = entries
		.filter_map(Result::ok)
		.filter_map(|entry| {
			let name = entry.file_name().to_string_lossy().into_owned();
			let index = name.strip_prefix("cpu")?.parse::<u32>().ok()?;
			Some((index, entry.path().to_string_lossy().into_owned()))
		})
		.collect();
	cpus.sort_by_key(|(index, _)| *index);
	cpus
		.into_iter()
		.map(|(index, path)| {
			format!(
				"cpu{index}:pkg={},core={},siblings={}",
				read(&format!("{path}/topology/physical_package_id")),
				read(&format!("{path}/topology/core_id")),
				read(&format!("{path}/topology/thread_siblings_list")),
			)
		})
		.collect::<Vec<_>>()
		.join(";")
}

fn frequency_policies() -> String {
	let Ok(entries) = std::fs::read_dir("/sys/devices/system/cpu/cpufreq") else {
		return "unavailable".into();
	};
	let mut policies: Vec<_> = entries
		.filter_map(Result::ok)
		.filter_map(|entry| {
			let name = entry.file_name().to_string_lossy().into_owned();
			name.starts_with("policy").then_some(name)
		})
		.collect();
	policies.sort();
	policies
		.into_iter()
		.map(|policy| {
			let root = format!("/sys/devices/system/cpu/cpufreq/{policy}");
			format!(
				"{policy}:cpus={},driver={},governor={},min_khz={},max_khz={},current_khz={}",
				read(&format!("{root}/related_cpus")),
				read(&format!("{root}/scaling_driver")),
				read(&format!("{root}/scaling_governor")),
				read(&format!("{root}/cpuinfo_min_freq")),
				read(&format!("{root}/cpuinfo_max_freq")),
				read(&format!("{root}/scaling_cur_freq")),
			)
		})
		.collect::<Vec<_>>()
		.join(";")
}

/// Emits read-only host/build/worktree facts before any benchmark timing begins.
pub fn print() {
	let root = workspace_root();
	let status = command_in(&root, "jj", &["status"]);
	let revision =
		command_in(&root, "jj", &["log", "-r", "@", "-n", "1", "--no-graph", "-T", "commit_id"]);
	let rustc = command("rustc", &["--version", "--verbose"]);
	let cargo = command("cargo", &["--version"]);
	let frequency = frequency_policies();
	let campaign_class = std::env::var("PYGLOT_BENCH_CAMPAIGN_CLASS")
		.unwrap_or_else(|_| "exploratory-under-load".into());
	let affinity = std::fs::read_to_string("/proc/self/status")
		.ok()
		.and_then(|status| {
			status.lines().find(|line| line.starts_with("Cpus_allowed_list:")).map(str::to_owned)
		})
		.unwrap_or_else(|| "unavailable".into());
	let timestamp =
		SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |duration| duration.as_secs());
	println!(
		"benchmark-environment,class={campaign_class:?},unix_seconds={timestamp},repo_root={:?},cpu_model={:?},cpu_online={:?},logical_cpus={:?},topology={:?},affinity={:?},frequency_policy={frequency:?},loadavg={:?},rustc={:?},cargo={:?},target={}-{},bench_optimized={},debug_assertions={},features=backend-bench:{},backend-bench-unprofiled:{},rustflags={:?},cargo_encoded_rustflags={:?},dependency_lock_hash={},jj_revision={:?},jj_status={:?}",
		root.display().to_string(),
		cpu_model(),
		read("/sys/devices/system/cpu/online"),
		std::thread::available_parallelism()
			.map_or_else(|_| "unavailable".into(), |n| n.get().to_string()),
		cpu_topology(),
		affinity,
		read("/proc/loadavg"),
		rustc,
		cargo,
		std::env::consts::ARCH,
		std::env::consts::OS,
		cfg!(not(debug_assertions)),
		cfg!(debug_assertions),
		cfg!(feature = "backend-bench"),
		cfg!(feature = "backend-bench-unprofiled"),
		std::env::var("RUSTFLAGS").unwrap_or_else(|_| "not-exported-at-runtime".into()),
		std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_else(|_| "not-exported-at-runtime".into()),
		lockfile_identity(&root),
		revision,
		status,
	);
}
