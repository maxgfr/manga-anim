//! Calls the Python workers: `uv run --project workers python -m mangaw.<task> <job.json>`.
//!
//! The job is a JSON file written by Rust; the worker writes its outputs where the job
//! says and Rust reads them back with serde, which validates the contract between the two sides.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::home::{cache_dir, draw_venv_dir, is_installed, venv_dir, workers_dir};

/// Exit code of a worker that has already printed a one-line error (mangaw.openrouter).
const EXIT_REPORTED: i32 = 3;

/// The worker already told the user what went wrong: nothing more to print.
#[derive(Debug)]
pub struct Reported;

impl std::fmt::Display for Reported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the worker reported an error")
    }
}

impl std::error::Error for Reported {}

/// A worker's uv project. Drawing has its own: its dependencies are incompatible with Magi.
#[derive(Clone, Copy)]
pub enum Env {
    Main,
    Draw,
}

impl Env {
    fn project(self) -> PathBuf {
        match self {
            Env::Main => workers_dir(),
            Env::Draw => workers_dir().join("draw"),
        }
    }

    fn venv(self) -> PathBuf {
        match self {
            Env::Main => venv_dir(),
            Env::Draw => draw_venv_dir(),
        }
    }

    fn package(self) -> &'static str {
        match self {
            Env::Main => "mangaw",
            Env::Draw => "mangadraw",
        }
    }
}

/// The command that sets up the Python workers with these extras. It names their venv: once
/// installed, that is not the one `uv sync` would create in the workers folder.
pub fn sync_command(extras: &[&str]) -> String {
    let extras: String = extras.iter().map(|e| format!(" --extra {e}")).collect();
    format!("UV_PROJECT_ENVIRONMENT=\"{}\" uv sync --project \"{}\"{extras}", venv_dir().display(), workers_dir().display())
}

pub fn run(task: &str, job: &impl Serialize, job_path: &Path) -> Result<()> {
    run_in(Env::Main, task, job, job_path)
}

pub fn run_in(env: Env, task: &str, job: &impl Serialize, job_path: &Path) -> Result<()> {
    if let Some(parent) = job_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(job_path, serde_json::to_string_pretty(job)?)?;
    let cache = cache_dir();
    let mut cmd = Command::new("uv");
    cmd.args(["run", "--quiet", "--project"]).arg(env.project());
    if is_installed() {
        // The install prefix is not ours: don't rewrite uv.lock there.
        cmd.arg("--frozen");
    }
    let status = cmd
        .args(["python", "-m", &format!("{}.{task}", env.package())])
        .arg(job_path)
        // Models and caches stay in the app folder, never in ~/.cache.
        .env("UV_PROJECT_ENVIRONMENT", env.venv())
        .env("HF_HOME", cache.join("huggingface"))
        .env("TORCH_HOME", cache.join("torch"))
        .env("UV_CACHE_DIR", cache.join("uv"))
        .env("XDG_CACHE_HOME", &cache)
        .env("MPLCONFIGDIR", cache.join("matplotlib"))
        .env("PYTORCH_ENABLE_MPS_FALLBACK", "1")
        .env("TOKENIZERS_PARALLELISM", "false")
        .env("TRANSFORMERS_VERBOSITY", "error")
        .env("PYTHONWARNINGS", "ignore")
        .status()
        .with_context(|| "uv not found: install it (brew install uv)")?;
    if status.code() == Some(EXIT_REPORTED) {
        return Err(Reported.into());
    }
    if !status.success() {
        bail!("worker {task} failed ({status}). Job: {}", job_path.display());
    }
    Ok(())
}
