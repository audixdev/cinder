use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=CINDER_GIT_REV");
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/index");
    let rev = std::env::var("CINDER_GIT_REV")
        .ok()
        .or_else(git_rev)
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=CINDER_GIT_REV={rev}");
}

fn git_rev() -> Option<String> {
    let out = Command::new("git")
        .args(["describe", "--always", "--dirty", "--exclude=*"])
        .output()
        .ok()?;
    let rev = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && !rev.trim().is_empty()).then(|| rev.trim().to_owned())
}
