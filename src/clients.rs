//! Generate data files and native Rust entry points. Prompts are passed as individual OS arguments.
use super::*;
use std::{
    env,
    ffi::OsString,
    os::unix::{
        fs::{DirBuilderExt, symlink},
        process::CommandExt,
    },
    process::Command,
};

fn launch(dir: &Path, client: &str, args: Vec<OsString>) -> Result<()> {
    let dir = dir.canonicalize()?;
    let mut cmd = Command::new(client);
    match client {
        "codex" => {
            let config = fs::read_to_string(dir.join("codex.toml"))?;
            for line in config.lines().skip(1).filter(|t| !t.trim().is_empty()) {
                let (key, value) = line.split_once('=').context("Invalid codex.toml")?;
                ensure!(
                    matches!(key.trim(), "command" | "args" | "tool_timeout_sec"),
                    "Unexpected Codex option"
                );
                cmd.arg("-c").arg(format!(
                    "mcp_servers.endnote_bridge.{}={}",
                    key.trim(),
                    value.trim()
                ));
            }
            cmd.args(args);
        }
        "claude" => {
            let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
            cmd.args(&args[..end])
                .arg("--mcp-config")
                .arg(dir.join("claude.json"))
                .args(&args[end..]);
        }
        _ => bail!("Expected codex or claude"),
    }
    Err(cmd.exec().into())
}
pub fn entry() -> Result<bool> {
    let mut args = env::args_os();
    let path = PathBuf::from(args.next().context("Missing program path")?);
    let launch_named = |name: &str, args: Vec<OsString>| {
        use std::os::unix::fs::PermissionsExt;
        // Preserve the symlink location, even if the launcher was found on PATH.
        let entry = if path.components().count() == 1 {
            env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .map(|dir| dir.join(&path))
                .find(|f| {
                    f.metadata()
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                })
                .context("Launcher not found on PATH")?
        } else {
            path.clone()
        };
        launch(parent(&entry), name, args)
    };
    match path.file_name().and_then(|s| s.to_str()) {
        Some("codex-endnote") => launch_named("codex", args.collect())?,
        Some("claude-endnote") => launch_named("claude", args.collect())?,
        _ if args.next().as_deref() == Some(std::ffi::OsStr::new("launch")) => {
            let dir = args.next().context("launch DIR codex|claude [ARGS]")?;
            let app = args.next().context("Choose codex or claude")?;
            launch(
                Path::new(&dir),
                app.to_str().unwrap_or_default(),
                args.collect(),
            )?
        }
        _ => return Ok(false),
    }
    Ok(true)
}
fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}
pub fn generate(root: &Path, lib: &Path, read_only: bool, out: Option<&Path>) -> Result<()> {
    let root = root.canonicalize()?;
    let lib = lib.canonicalize()?;
    ensure!(
        root.is_dir() && lib.is_file() && matches!(ext(&lib).as_str(), "enl" | "eni" | "xml"),
        "Choose a project directory and library"
    );
    let cmd = env::current_exe()?.canonicalize()?;
    let mut args = vec![
        json!("serve"),
        json!("--root"),
        json!(root),
        json!("--library"),
        json!(lib),
    ];
    if read_only {
        args.push(json!("--read-only"))
    }
    let config = |command: V, args: &[V]| json!({"mcpServers":{"endnote_bridge":{"command":command,"args":args}}});
    let toml = format!(
        "[mcp_servers.endnote_bridge]\ncommand = {}\nargs = {}\ntool_timeout_sec = 300\n",
        json!(cmd),
        json!(args)
    );
    let claude = config(json!(cmd), &args);
    let Some(dir) = out else {
        println!("{toml}\n{claude:#}");
        return Ok(());
    };
    fs::create_dir_all(parent(dir))?;
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    fs::write(dir.join("codex.toml"), toml)?;
    save_json(&dir.join("claude.json"), &claude)?;
    if let Ok(distro) = env::var("WSL_DISTRO_NAME") {
        let mut w = vec![
            json!("--distribution"),
            json!(distro),
            json!("--exec"),
            json!(cmd),
        ];
        w.extend(args);
        save_json(&dir.join("windows.json"), &config(json!("wsl.exe"), &w))?
    }
    for name in ["codex", "claude"] {
        let dest = dir.join(format!("{name}-endnote"));
        if symlink(&cmd, &dest).is_ok() {
            println!("{}", dest.display())
        } else {
            println!("{} launch {} {name}", quoted(&cmd), quoted(dir))
        }
    }
    Ok(())
}

#[test]
fn fallback_quotes_paths() {
    assert_eq!(quoted(Path::new("O'Brien 稿件")), r"'O'\''Brien 稿件'");
}
