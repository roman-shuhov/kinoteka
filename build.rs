//! Stamps the build with when it was made and, where git can say, from which commit, so that a running
//! server can tell which build it is: the version number alone does not change between two builds.

fn main() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // A reproducible build names its own time.
    let built = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(now);
    println!("cargo:rustc-env=KINOTEKA_BUILT={built}");
    // The commit: handed in (an image build has no .git to ask), or asked of git, or not known.
    let commit = std::env::var("KINOTEKA_COMMIT").ok().filter(|c| !c.trim().is_empty()).or_else(|| {
        let out = std::process::Command::new("git").args(["rev-parse", "--short", "HEAD"]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    });
    println!("cargo:rustc-env=KINOTEKA_COMMIT={}", commit.unwrap_or_default().chars().take(12).collect::<String>());
    for path in ["src", "web", "Cargo.toml", "Cargo.lock", "build.rs", ".git/HEAD"] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!("cargo:rerun-if-env-changed=KINOTEKA_COMMIT");
}
