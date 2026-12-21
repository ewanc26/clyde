//! Records the git commit being built, so `!source` can point at the exact source.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=CLYDE_COMMIT");
    // A build without a git checkout (a Docker build) passes the commit in.
    let given = std::env::var("CLYDE_COMMIT")
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    if let Some(commit) = given.or_else(from_git) {
        println!("cargo:rustc-env=CLYDE_COMMIT={commit}");
    }
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/refs");
}

fn from_git() -> Option<String> {
    Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}
