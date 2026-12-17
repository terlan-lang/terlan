use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::CliCommand;

const MANIFEST_FILE: &str = "terlan.toml";
/// One project diagnostic and the suggested correction.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DoctorFinding {
    path: PathBuf,
    code: &'static str,
    message: String,
    fix: String,
}

impl DoctorFinding {
    /// Renders one finding in a stable text format.
    fn render(&self) -> String {
        format!(
            "{}: {}: {}\n  fix: {}",
            self.path.display(),
            self.code,
            self.message,
            self.fix
        )
    }
}

/// Validates the project manifest without building or modifying the project.
pub(crate) fn run(cmd: CliCommand) -> ExitCode {
    let project_dir = match parse_doctor_args(&cmd.args) {
        Ok(path) => path,
        Err(message) => {
            eprintln!("{message}");
            crate::print_command_usage("doctor");
            return ExitCode::from(2);
        }
    };

    match doctor_project(&project_dir) {
        Ok(findings) if findings.is_empty() => {
            println!("terlc doctor: ok");
            ExitCode::SUCCESS
        }
        Ok(findings) => {
            for finding in findings {
                println!("{}", finding.render());
            }
            ExitCode::from(1)
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

/// Parses command-local `doctor` args.
fn parse_doctor_args(args: &[String]) -> Result<PathBuf, String> {
    match args {
        [] => Ok(PathBuf::from(".")),
        [flag] if matches!(flag.as_str(), "--help" | "-h") => {
            Err("terlc doctor accepts one optional project directory".to_string())
        }
        [path] if !path.starts_with('-') => Ok(PathBuf::from(path)),
        [flag] if flag.starts_with('-') => Err(format!("unknown terlc doctor option: {flag}")),
        _ => Err("terlc doctor accepts at most one project directory".to_string()),
    }
}

/// Use the build parser so diagnostics follow the supported manifest schema.
fn doctor_project(project_dir: &Path) -> Result<Vec<DoctorFinding>, String> {
    let root = project_dir.canonicalize().map_err(|err| {
        format!(
            "cannot open project directory {}: {err}",
            project_dir.display()
        )
    })?;
    if !root.is_dir() {
        return Err(format!("{} is not a directory", project_dir.display()));
    }

    let path = root.join(MANIFEST_FILE);
    if !path
        .try_exists()
        .map_err(|error| format!("{}: {error}", path.display()))?
    {
        return Ok(Vec::new());
    }
    match crate::commands::build::project_manifest::read_project_manifest(&path) {
        Ok(_) => Ok(Vec::new()),
        Err(message) => Ok(vec![DoctorFinding {
            path: PathBuf::from(MANIFEST_FILE),
            code: "doctor_invalid_manifest",
            message,
            fix: "correct the project manifest and rerun `terlc doctor`".to_string(),
        }]),
    }
}

#[cfg(test)]
mod doctor_test;
