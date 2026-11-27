#[cfg(feature = "gui")]
use sha2::{Digest, Sha256};
use std::{
    env,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "src/build_guard.rs"]
mod build_guard;

#[cfg(feature = "gui")]
const FRONTEND_DIST_HASH_DOMAIN: &[u8] = b"hub.desktop-frontend-dist.v1\0";

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    guard_runtime_e2e();
    let repo_root = manifest_dir
        .join("../../..")
        .canonicalize()
        .expect("desktop build requires repository root");
    emit_git_reruns(&repo_root);
    emit_executable_input_reruns(&repo_root, &manifest_dir);
    emit_bundled_yapps(&manifest_dir);
    println!("cargo:rerun-if-env-changed=PROFILE");
    for feature in [
        "CARGO_FEATURE_DEFAULT",
        "CARGO_FEATURE_CUSTOM_PROTOCOL",
        "CARGO_FEATURE_WEBDRIVER",
        "CARGO_FEATURE_GUI",
    ] {
        println!("cargo:rerun-if-env-changed={feature}");
    }

    let build_timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("desktop build clock predates Unix epoch")
        .as_secs();
    println!("cargo:rustc-env=HUB_DESKTOP_BUILD_TIMESTAMP={build_timestamp}");
    let source_sha = git_source_sha(&repo_root);
    let worktree_state = git_worktree_state(&repo_root);
    // The webview's files are part of the app only; the headless server has none.
    #[cfg(feature = "gui")]
    let frontend_dist_sha256 = frontend_dist_sha256(&manifest_dir.join("../dist"));
    #[cfg(not(feature = "gui"))]
    let frontend_dist_sha256 = "none";
    let profile = env::var("PROFILE").expect("desktop build profile");
    assert!(
        !profile.is_empty()
            && profile
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "desktop build profile is invalid"
    );
    let mut features = env::vars()
        .filter_map(|(key, value)| {
            (value == "1" && key != "CARGO_FEATURE_DEFAULT")
                .then(|| key.strip_prefix("CARGO_FEATURE_").map(str::to_owned))
                .flatten()
        })
        .map(|feature| feature.to_ascii_lowercase().replace('_', "-"))
        .collect::<Vec<_>>();
    features.sort_unstable();
    features.dedup();
    println!("cargo:rustc-env=HUB_DESKTOP_BUILD_SOURCE_SHA={source_sha}");
    println!("cargo:rustc-env=HUB_DESKTOP_BUILD_WORKTREE_STATE={worktree_state}");
    println!("cargo:rustc-env=HUB_DESKTOP_BUILD_FRONTEND_DIST_SHA256={frontend_dist_sha256}");
    println!("cargo:rustc-env=HUB_DESKTOP_BUILD_PROFILE={profile}");
    println!(
        "cargo:rustc-env=HUB_DESKTOP_BUILD_FEATURES={}",
        features.join(",")
    );
    // Tauri's default Windows manifest (Common Controls v6) plus the segment heap
    // (Windows 10 2004+): the NT/LFH process heap kept far more committed than allocated.
    #[cfg(feature = "gui")]
    if let Err(error) = tauri_build::try_build(
        tauri_build::Attributes::new()
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
    ) {
        println!("{error:#}");
        std::process::exit(1);
    }
    // Without the app (the headless server), the `desktop`/`mobile` cfgs tauri-build sets.
    #[cfg(not(feature = "gui"))]
    {
        println!("cargo:rustc-check-cfg=cfg(desktop)");
        println!("cargo:rustc-check-cfg=cfg(mobile)");
        let mobile = matches!(
            env::var("CARGO_CFG_TARGET_OS").as_deref(),
            Ok("android" | "ios")
        );
        println!(
            "cargo:rustc-cfg={}",
            if mobile { "mobile" } else { "desktop" }
        );
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        cc::Build::new()
            .file(manifest_dir.join("src/ios_audio_bridge.m"))
            .file(manifest_dir.join("src/ios_backup_exclusion.m"))
            .file(manifest_dir.join("src/ios_privacy_cover.m"))
            .flag("-fobjc-arc")
            .compile("ios_audio_bridge");
        println!("cargo:rustc-link-lib=framework=AVFAudio");
        println!("cargo:rustc-link-lib=framework=AudioToolbox");
        println!("cargo:rustc-link-lib=framework=Foundation");
        // The app target's Swift defines these (`@_cdecl`) and Xcode links the staticlib
        // against it; the cdylib Cargo also builds never meets the Swift objects.
        for symbol in [
            "hub_ios_background_task_begin",
            "hub_ios_background_task_end",
            "hub_ios_clear_notifications",
            "hub_ios_set_transfer_assertion",
        ] {
            println!("cargo:rustc-link-arg-cdylib=-Wl,-U,_{symbol}");
        }
    }
    // T13 SS8: the native screen capture uses ScreenCaptureKit (macOS 12.3,
    // its picker 14), and a share's sound Core Audio's process taps (14.2),
    // both linked weakly so an older macOS still starts Hub, only without
    // screen sharing or its sound; nothing of either is touched before the
    // version check.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,CoreAudio");
    }
    // Windows gives the main thread 1 MiB of stack, where Tauri runs synchronous commands and
    // window callbacks; starting a device pairing overflowed it (2026-10-15). 8 MiB, as the
    // main thread has on macOS and Linux.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        // The mini app runner links wry's WebView2 code into this library, which
        // imports a Common Controls v6 symbol (`TaskDialogIndirect`). Test
        // binaries do not get tauri-build's binary resource, so the manifest is
        // linked into each final artifact here instead; without it the loader
        // picks comctl32 v5 and fails with STATUS_ENTRYPOINT_NOT_FOUND before
        // the first test runs.
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTINPUT:{}",
            manifest_dir.join("windows-app-manifest.xml").display()
        );
    }
}

fn guard_runtime_e2e() {
    use build_guard::{RUNTIME_E2E, RUNTIME_SIGNING_ENV, SWARM_HOOKS};

    let features = [&RUNTIME_E2E, &SWARM_HOOKS];
    for feature in features {
        println!("cargo:rerun-if-env-changed={}", feature.cargo_feature);
        println!("cargo:rerun-if-env-changed={}", feature.marker);
    }
    for key in RUNTIME_SIGNING_ENV {
        println!("cargo:rerun-if-env-changed={key}");
    }
    for feature in features {
        if let Err(message) = build_guard::guard(feature, |key| env::var_os(key).is_some()) {
            panic!("{message}");
        }
    }
}

#[cfg(feature = "gui")]
fn frontend_dist_sha256(root: &Path) -> String {
    let root = root
        .canonicalize()
        .expect("desktop build requires frontend dist");
    let mut files = Vec::new();
    collect_dist_files(&root, &root, &mut files);
    assert!(!files.is_empty(), "desktop frontend dist is empty");
    files.sort_unstable_by(|left, right| left.0.cmp(&right.0));

    let mut hasher = Sha256::new();
    hasher.update(FRONTEND_DIST_HASH_DOMAIN);
    for (relative, path) in files {
        let relative = relative.as_bytes();
        let bytes = fs::read(path).expect("desktop frontend dist file read failed");
        hasher.update(
            u64::try_from(relative.len())
                .expect("desktop frontend dist path is too long")
                .to_be_bytes(),
        );
        hasher.update(relative);
        hasher.update(
            u64::try_from(bytes.len())
                .expect("desktop frontend dist file is too large")
                .to_be_bytes(),
        );
        hasher.update(bytes);
    }
    let mut encoded = String::with_capacity(64);
    for byte in hasher.finalize() {
        write!(&mut encoded, "{byte:02x}").expect("desktop frontend dist hash encode failed");
    }
    encoded
}

#[cfg(feature = "gui")]
fn collect_dist_files(root: &Path, directory: &Path, files: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(directory).expect("desktop frontend dist directory read failed") {
        let entry = entry.expect("desktop frontend dist entry read failed");
        let file_type = entry
            .file_type()
            .expect("desktop frontend dist entry type failed");
        let path = entry.path();
        if file_type.is_dir() {
            collect_dist_files(root, &path, files);
            continue;
        }
        assert!(
            file_type.is_file(),
            "desktop frontend dist contains a non-file entry"
        );
        let relative = path
            .strip_prefix(root)
            .expect("desktop frontend dist path escaped root")
            .components()
            .map(|component| {
                component
                    .as_os_str()
                    .to_str()
                    .expect("desktop frontend dist path is not UTF-8")
            })
            .collect::<Vec<_>>()
            .join("/");
        assert!(!relative.is_empty(), "desktop frontend dist path is empty");
        files.push((relative, path));
    }
}

fn emit_executable_input_reruns(repo_root: &Path, manifest_dir: &Path) {
    for path in [
        repo_root.join("Cargo.toml"),
        repo_root.join("Cargo.lock"),
        repo_root.join("crates"),
        repo_root.join("vendor"),
        manifest_dir.join("Cargo.toml"),
        manifest_dir.join("build.rs"),
        manifest_dir.join("windows-app-manifest.xml"),
        manifest_dir.join("src"),
        manifest_dir.join("testdata"),
        manifest_dir.join("icons"),
        manifest_dir.join("operator"),
        manifest_dir.join("tauri.conf.json"),
        manifest_dir.join("tauri.linux.conf.json"),
        manifest_dir.join("tauri.macos.conf.json"),
        manifest_dir.join("../src"),
        manifest_dir.join("../dist"),
        manifest_dir.join("../index.html"),
        manifest_dir.join("../package.json"),
        manifest_dir.join("../package-lock.json"),
        manifest_dir.join("../tsconfig.json"),
        manifest_dir.join("../vite.config.ts"),
    ] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn git_source_sha(repo_root: &Path) -> String {
    // A release export has no Git metadata. Its source commit is a build input.
    if !repo_root.join(".git").exists() {
        let sha = fs::read_to_string(repo_root.join(".source-commit"))
            .expect("source archive requires .source-commit");
        let sha = sha.trim().to_owned();
        assert!(
            sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "source archive commit is invalid"
        );
        return sha;
    }
    let output = Command::new("git")
        .args(["-C"])
        .arg(repo_root)
        .args(["rev-parse", "HEAD"])
        .output()
        .expect("desktop build requires git");
    assert!(
        output.status.success(),
        "desktop build git HEAD query failed"
    );
    let sha = String::from_utf8(output.stdout)
        .expect("desktop build git SHA is UTF-8")
        .trim()
        .to_ascii_lowercase();
    assert!(
        sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "desktop build git SHA is invalid"
    );
    sha
}

fn git_worktree_state(repo_root: &Path) -> &'static str {
    if !repo_root.join(".git").exists() {
        return "exported";
    }
    // `git status` can call a stat-only touch of a CRLF file dirty until the
    // index is refreshed. Compare content instead: the build must be clean, not
    // byte-for-byte timestamp identical.
    let _ = Command::new("git")
        .args(["-C"])
        .arg(repo_root)
        .args(["update-index", "--refresh"])
        .output();
    let clean = |args: &[&str]| {
        Command::new("git")
            .args(["-C"])
            .arg(repo_root)
            .args(args)
            .output()
            .expect("desktop build requires git worktree status")
            .status
            .success()
    };
    let untracked = Command::new("git")
        .args(["-C"])
        .arg(repo_root)
        .args(["ls-files", "--others", "--exclude-standard"])
        .output()
        .expect("desktop build requires git worktree status");
    assert!(
        untracked.status.success(),
        "desktop build git untracked query failed"
    );
    if clean(&["diff", "--quiet"])
        && clean(&["diff", "--cached", "--quiet"])
        && untracked.stdout.is_empty()
    {
        "clean"
    } else {
        "dirty"
    }
}

fn emit_git_reruns(repo_root: &Path) {
    if !repo_root.join(".git").exists() {
        println!(
            "cargo:rerun-if-changed={}",
            repo_root.join(".source-commit").display()
        );
        return;
    }
    let dot_git = repo_root.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        println!("cargo:rerun-if-changed={}", dot_git.display());
        let pointer = fs::read_to_string(&dot_git).expect("desktop build gitdir pointer");
        let value = pointer
            .trim()
            .strip_prefix("gitdir: ")
            .expect("desktop build gitdir pointer is invalid");
        let path = PathBuf::from(value);
        if path.is_absolute() {
            path
        } else {
            repo_root.join(path)
        }
    };
    let common_dir_file = git_dir.join("commondir");
    let common_dir = match fs::read_to_string(&common_dir_file) {
        Ok(value) => {
            println!("cargo:rerun-if-changed={}", common_dir_file.display());
            let path = PathBuf::from(value.trim());
            if path.is_absolute() {
                path
            } else {
                git_dir.join(path)
            }
        }
        Err(_) => git_dir.clone(),
    };
    let head = git_dir.join("HEAD");
    println!("cargo:rerun-if-changed={}", head.display());
    println!(
        "cargo:rerun-if-changed={}",
        common_dir.join("packed-refs").display()
    );
    if let Ok(value) = fs::read_to_string(&head)
        && let Some(reference) = value.trim().strip_prefix("ref: ")
    {
        assert!(
            !reference.is_empty()
                && reference
                    .split('/')
                    .all(|part| !part.is_empty() && part != "." && part != ".."),
            "desktop build git HEAD ref is invalid"
        );
        println!(
            "cargo:rerun-if-changed={}",
            git_dir.join(reference).display()
        );
        if common_dir != git_dir {
            println!(
                "cargo:rerun-if-changed={}",
                common_dir.join(reference).display()
            );
        }
    }
}

/// The official Yapps shipped inside the app: every `.xdc` in `yapps/`, listed at build time, so
/// adding a sample is a data change (`src/my_yapps/bundled.rs` includes the generated list).
fn emit_bundled_yapps(manifest_dir: &Path) {
    let directory = manifest_dir.join("yapps");
    println!("cargo:rerun-if-changed={}", directory.display());
    let mut files = fs::read_dir(&directory)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|extension| extension == "xdc"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    files.sort();
    let mut source = String::from("pub(crate) const BUNDLED_YAPPS: &[(&str, &[u8])] = &[\n");
    for path in files {
        println!("cargo:rerun-if-changed={}", path.display());
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("a bundled Yapp file name is UTF-8");
        writeln!(
            source,
            "    ({name:?}, include_bytes!({:?})),",
            path.display().to_string()
        )
        .expect("writing to a string");
    }
    source.push_str("];\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out.join("bundled_yapps.rs"), source).expect("write the bundled Yapps list");
}
