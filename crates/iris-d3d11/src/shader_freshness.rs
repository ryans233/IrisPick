//! Freshness gate for the committed precompiled shaders.
//!
//! Every `.hlsl` in `shaders/` is compiled together with its checked-in `.cso`
//! (editing a `.hlsl` without regenerating the `.cso` is a silent bug). On
//! Windows this test recompiles each entry point with `fxc`
//! and byte-compares the result against the committed `.cso`. Keep the flags
//! below in sync with `shaders/README.md`.
//!
//! Entry points and profiles are derived from the shader sources; git history
//! records no fxc invocation, so the canonical regeneration commands live in
//! `shaders/README.md` and this test enforces exactly those commands.

/// (source .hlsl, entry point, profile, compiled .cso)
const SHADERS: &[(&str, &str, &str, &str)] = &[
    ("fullscreen_vs.hlsl", "main", "vs_5_0", "fullscreen_vs.cso"),
    ("tonemap_ps.hlsl", "main", "ps_5_0", "tonemap_ps.cso"),
    ("canvas_ps.hlsl", "main", "ps_5_0", "canvas_ps.cso"),
    ("comp_ps.hlsl", "main", "ps_5_0", "comp_ps.cso"),
    ("mask.hlsl", "vs", "vs_5_0", "mask_vs.cso"),
    ("mask.hlsl", "ps", "ps_5_0", "mask_ps.cso"),
    ("effects.hlsl", "blur_ps", "ps_5_0", "blur_ps.cso"),
    (
        "effects.hlsl",
        "mosaic_down_ps",
        "ps_5_0",
        "mosaic_down_ps.cso",
    ),
    ("effects.hlsl", "mosaic_up_ps", "ps_5_0", "mosaic_up_ps.cso"),
    ("blit_mask_ps.hlsl", "ps", "ps_5_0", "blit_mask_ps.cso"),
    ("egui.hlsl", "vs", "vs_5_0", "egui_vs.cso"),
    ("egui.hlsl", "ps", "ps_5_0", "egui_ps.cso"),
];

/// Locate `fxc.exe`: first on PATH, then in the newest Windows SDK under
/// `%ProgramFiles(x86)%\Windows Kits\10\bin\<version>\x64`.
fn find_fxc() -> std::path::PathBuf {
    let fxc = std::path::Path::new("fxc.exe");
    if let Ok(output) = std::process::Command::new("where").arg("fxc").output()
        && output.status.success()
        && let Some(first) = String::from_utf8_lossy(&output.stdout).lines().next()
    {
        let p = std::path::PathBuf::from(first.trim());
        if p.is_file() {
            return p;
        }
    }
    let program_files =
        std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    let kits = std::path::Path::new(&program_files)
        .join("Windows Kits")
        .join("10")
        .join("bin");
    if let Ok(entries) = std::fs::read_dir(&kits) {
        let mut versions: Vec<_> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.join("x64").join(fxc).is_file())
            .collect();
        versions.sort();
        if let Some(newest) = versions.pop() {
            return newest.join("x64").join(fxc);
        }
    }
    panic!(
        "fxc.exe not found on PATH or under {}\\Windows Kits\\10\\bin. \
         Install the Windows SDK (winsdk via Visual Studio, or winget install \
         Microsoft.WindowsSDK.10.0) and rerun; skipping the shader freshness \
         check would allow a stale .cso to be committed.",
        program_files
    );
}

#[test]
fn committed_cso_matches_recompiled_hlsl() {
    let fxc = find_fxc();
    let shaders = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
    let mut failures = Vec::new();
    for (src, entry, profile, cso) in SHADERS {
        let src_path = shaders.join(src);
        let cso_path = shaders.join(cso);
        let tmp = std::env::temp_dir().join(format!(
            "iris-d3d11-freshness-{}-{}",
            src.trim_end_matches(".hlsl"),
            entry
        ));
        let tmp = tmp.with_extension("cso");
        let status = std::process::Command::new(&fxc)
            .arg("/nologo")
            .arg("/T")
            .arg(profile)
            .arg("/E")
            .arg(entry)
            .arg("/I")
            .arg(&shaders)
            .arg("/Fo")
            .arg(&tmp)
            .arg(&src_path)
            .current_dir(&shaders)
            .output()
            .expect("failed to spawn fxc");
        if !status.status.success() {
            failures.push(format!(
                "{}: /E {} /T {} failed to compile:\n{}",
                src,
                entry,
                profile,
                String::from_utf8_lossy(&status.stderr)
            ));
            continue;
        }
        let fresh = std::fs::read(&tmp).unwrap_or_else(|e| panic!("read {}: {}", tmp.display(), e));
        let committed = std::fs::read(&cso_path).unwrap_or_else(|e| {
            panic!(
                "read {}: {} (is the .cso committed?)",
                cso_path.display(),
                e
            )
        });
        if fresh != committed {
            failures.push(format!(
                "{} is stale (entry {}, profile {}). Regenerate with:\n\
                 fxc /nologo /T {profile} /E {entry} /Fo shaders/{cso} shaders/{src}",
                cso, entry, profile
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "committed .cso files out of date:\n{}",
        failures.join("\n---\n")
    );
}
