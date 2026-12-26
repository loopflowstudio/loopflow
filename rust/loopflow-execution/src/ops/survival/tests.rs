use super::*;
use std::{fs, process::Command};

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        repo.git(0, &["init", "-q", "-b", "main"]);
        repo
    }

    fn git(&self, day: i64, args: &[&str]) {
        let date = format!("{} +0000", 1700000000 + day * 86400);
        let output = Command::new("git")
            .current_dir(self.0.path())
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn commit(&self, day: i64, title: &str, files: &[(&str, &str)]) {
        for (path, contents) in files {
            let path = self.0.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        self.git(day, &["add", "-A"]);
        self.git(day, &["commit", "--allow-empty", "-m", title]);
    }

    fn report(&self) -> SurvivalReport {
        report(self.0.path(), "HEAD", None).unwrap()
    }
}

impl SurvivalReport {
    fn pr(&self, number: u64) -> &PrSurvival {
        self.pull_requests
            .iter()
            .find(|p| p.number == number)
            .unwrap()
    }
}

#[test]
fn renames_and_extractions_keep_credit_even_for_braces_and_blanks() {
    let repo = Repo::new();
    repo.commit(0, "base", &[("dest", "other\n")]);
    repo.commit(
        1,
        "land (#1)",
        &[("a file", "fn demo() {\n\n    run();\n}\nkeep\n")],
    );
    repo.git(2, &["mv", "a file", "b"]);
    repo.commit(2, "rename (#2)", &[]);
    repo.commit(
        3,
        "extract (#3)",
        &[
            ("b", "keep\n"),
            ("dest", "other\n  fn demo() {\n\n run();\n }\n"),
        ],
    );
    repo.commit(8, "boundary", &[("b", "")]);
    repo.commit(9, "later", &[("dest", "other\n")]);
    repo.commit(31, "tip", &[]);
    let result = repo.report();
    assert_eq!(result.pr(1).days_7, Some(0.8));
    assert_eq!(result.pr(1).days_30, Some(0.));
    assert_eq!(result.pr(1).fate, Some(PrFate::Rewritten));
    for number in [2, 3] {
        assert_eq!(result.pr(number).added_lines, 0);
        assert_eq!(result.pr(number).fate, None);
    }
    assert_eq!(result.by_flow[0].days_7.prs, 1);
    assert_eq!(result.by_flow[0].days_90.median, None);
}

#[test]
fn silent_inverse_after_intervening_edit_is_scoped_to_measured_horizon() {
    let repo = Repo::new();
    repo.commit(0, "base", &[("a", "old\n")]);
    repo.commit(1, "change (#1)", &[("a", "one\ntwo\nthree\n")]);
    repo.commit(2, "append (#2)", &[("a", "one\ntwo\nthree\nextra\n")]);
    repo.commit(9, "restore previous config (#3)", &[("a", "old\nextra\n")]);
    let early = repo.report();
    assert_eq!(early.pr(1).fate, Some(PrFate::BuiltOn));
    assert_eq!(early.pr(1).reverted_by_pr, None);
    repo.commit(91, "tip", &[]);
    let result = repo.report();
    assert_eq!(result.pr(1).days_7, Some(1.));
    assert_eq!(result.pr(1).days_30, Some(0.));
    assert_eq!(result.pr(1).fate, Some(PrFate::Reverted));
    assert_eq!(result.pr(1).fate_horizon_days, Some(90));
    assert_eq!(result.pr(1).reverted_by_pr, Some(3));
    assert_eq!(result.pr(2).fate, Some(PrFate::BuiltOn));
}

#[test]
fn merge_exclusions_and_tip_relative_window() {
    let repo = Repo::new();
    repo.commit(
        0,
        "first (#1)",
        &[(".gitattributes", "attr linguist-generated=true\n")],
    );
    repo.git(8, &["checkout", "-b", "topic"]);
    repo.commit(
        8,
        "side (#99)",
        &[
            ("test_fixture.rs", "code\n"),
            ("attr", "hidden\n"),
            ("Cargo.lock", "a\nb\n"),
            ("fixtures/a", "example\n"),
            ("a.snap", "expected\n"),
            ("header", "// DO NOT EDIT\nbody\n"),
        ],
    );
    repo.git(9, &["checkout", "main"]);
    repo.git(
        9,
        &[
            "merge",
            "--no-ff",
            "topic",
            "-m",
            "Merge pull request #2 from topic",
        ],
    );
    repo.commit(10, "direct", &[]);
    let result = report(repo.0.path(), "HEAD", Some("2d")).unwrap();
    assert_eq!(result.commits.first_parent, 2);
    assert_eq!(result.commits.direct, 1);
    assert_eq!(result.pull_requests.len(), 1);
    assert_eq!(result.pr(2).added_lines, 1);
    assert_eq!(result.pr(2).fate, None);
    assert_eq!(result.excluded.generated, 3);
    assert_eq!(result.excluded.lockfile, 2);
    assert_eq!(result.excluded.fixture, 1);
    assert_eq!(result.excluded.golden, 1);
    assert_eq!(result.by_flow[0].days_7.prs, 0);
}

#[test]
fn pure_addition_undone_before_first_horizon() {
    let repo = Repo::new();
    repo.commit(0, "add (#1)", &[("a", "one\ntwo\nthree\n")]);
    repo.git(1, &["rm", "a"]);
    repo.commit(1, "remove (#2)", &[]);
    let result = repo.report();
    assert_eq!(result.pr(1).fate, Some(PrFate::Reverted));
    assert_eq!(result.pr(1).fate_horizon_days, None);
    assert_eq!(result.pr(2).fate, None);
}

#[test]
fn a_single_long_move_keeps_credit_and_an_unrelated_rewrite_is_no_revert() {
    let repo = Repo::new();
    repo.commit(0, "base", &[("file", "before\n")]);
    repo.commit(1, "change (#1)", &[("file", "one\ntwo\nthree\n")]);
    repo.commit(
        2,
        "land (#2)",
        &[("source", "a long enough line to move\n")],
    );
    repo.commit(
        3,
        "Revert (#3)",
        &[
            ("file", "different\n"),
            ("source", ""),
            ("dest", "a long enough line to move\n"),
        ],
    );
    repo.commit(10, "tip", &[]);
    let result = repo.report();
    assert_eq!(result.pr(1).fate, Some(PrFate::Rewritten));
    assert_eq!(result.pr(2).fate, Some(PrFate::Untouched));
    assert_eq!(result.pr(3).added_lines, 1);
    assert_eq!(result.by_flow[0].days_7.median, Some(1.));
}

#[test]
fn deleting_a_subsystem_is_not_an_inverse_of_every_file_addition() {
    let repo = Repo::new();
    repo.commit(0, "base", &[("other", "a\nb\nc\nd\n")]);
    repo.commit(1, "add (#1)", &[("a", "one\ntwo\nthree\n")]);
    repo.git(2, &["rm", "a", "other"]);
    repo.commit(2, "reorganize", &[]);
    repo.commit(8, "tip", &[]);
    assert_eq!(repo.report().pr(1).fate, Some(PrFate::Rewritten));
}

#[test]
fn a_renamed_directory_and_duplicate_extraction_do_not_double_credit() {
    let repo = Repo::new();
    repo.commit(
        0,
        "add (#1)",
        &[("src/a", "one\ntwo\n"), ("src/b", "three\n")],
    );
    repo.git(1, &["mv", "src", "lib"]);
    repo.commit(1, "move (#2)", &[]);
    repo.commit(
        2,
        "split (#3)",
        &[("lib/a", ""), ("lib/b", "three\none\ntwo\none\ntwo\n")],
    );
    repo.commit(9, "tip", &[]);
    let result = repo.report();
    assert_eq!(result.pr(1).days_7, Some(1.));
    assert_eq!(result.pr(2).added_lines, 0);
    assert_eq!(result.pr(3).added_lines, 2);
}
