use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use ccusage_adapter_common::{
    dedupe::dedupe_preferred,
    roots::{self, RootsEnv},
    visit_file_candidates,
};

use crate::{Diagnostics, Result};

pub(super) const ANDORRACODE_HOME_ENV: &str = "ANDORRACODE_HOME";
const ANDORRA_HOME_DIR_NAME: &str = ".andorracode";
const TRAJECTORIES_DIR_NAME: &str = "trajectories";
const RUNS_DIR_NAME: &str = "runs";

fn roots() -> Vec<PathBuf> {
    roots::resolve(RootsEnv::List(ANDORRACODE_HOME_ENV), || {
        crate::cli::home::home_dir()
            .map(|home| home.join(ANDORRA_HOME_DIR_NAME))
            .into_iter()
            .collect()
    })
}

fn is_jsonl_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
}

fn discover_jsonl_in(subdir: &str, diagnostics: &Diagnostics) -> Result<Vec<PathBuf>> {
    struct Candidate {
        order: usize,
        file: PathBuf,
        identity: PathBuf,
    }

    let dirs = roots()
        .into_iter()
        .map(|root| root.join(subdir))
        .collect::<Vec<_>>();
    let mut found = Vec::new();
    let mut order = 0usize;
    let _ = visit_file_candidates(
        &dirs,
        &|_, path| is_jsonl_file(path),
        &mut |entry| {
            found.push(Candidate {
                order,
                file: entry.path,
                identity: entry.identity,
            });
            order += 1;
            ControlFlow::Continue(())
        },
        diagnostics,
    );

    let deduped = dedupe_preferred(
        found,
        |candidate| candidate.identity.clone(),
        |next, old| next.order < old.order,
    );
    let mut files = deduped
        .into_iter()
        .map(|candidate| candidate.file)
        .collect::<Vec<_>>();
    files.sort();
    Ok(files)
}

pub(super) fn discover_trajectory_files(diagnostics: &Diagnostics) -> Result<Vec<PathBuf>> {
    discover_jsonl_in(TRAJECTORIES_DIR_NAME, diagnostics)
}

pub(super) fn discover_run_files(diagnostics: &Diagnostics) -> Result<Vec<PathBuf>> {
    discover_jsonl_in(RUNS_DIR_NAME, diagnostics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::{Environment, fs_fixture};

    #[test]
    fn discovers_trajectories_and_runs_under_andorracode_home() {
        let fixture = fs_fixture!({
            "trajectories/session-1.jsonl": "",
            "trajectories/ignore.json": "",
            "runs/run-1.jsonl": "",
            "runs/run-1.json": "",
        });
        Environment::with_var(ANDORRACODE_HOME_ENV, fixture.root()).run(|| {
            let diagnostics = Diagnostics::new("andorra");
            let trajectories = discover_trajectory_files(&diagnostics).unwrap();
            let runs = discover_run_files(&diagnostics).unwrap();

            assert_eq!(trajectories, vec![fixture.path("trajectories/session-1.jsonl")]);
            assert_eq!(runs, vec![fixture.path("runs/run-1.jsonl")]);
        });
    }

    #[test]
    fn falls_back_to_default_home_dot_andorracode() {
        let fixture = fs_fixture!({
            ".andorracode/trajectories/abc.jsonl": "",
        });
        Environment::with_vars([
            ("HOME", Some(fixture.root().into())),
            ("USERPROFILE", Some(fixture.root().into())),
            (ANDORRACODE_HOME_ENV, None),
        ])
        .run(|| {
            let diagnostics = Diagnostics::new("andorra");
            let trajectories = discover_trajectory_files(&diagnostics).unwrap();
            assert_eq!(
                trajectories,
                vec![fixture.path(".andorracode/trajectories/abc.jsonl")]
            );
        });
    }
}
