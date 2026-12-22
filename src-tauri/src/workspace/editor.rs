use crate::workspace::git::expand_tilde;
use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct EditorSpec {
    cli: &'static str,
    macos_app: &'static str,
    extra_cli_paths: &'static [&'static str],
}

fn lookup_editor_spec(editor: &str) -> Option<EditorSpec> {
    match editor.trim().to_lowercase().as_str() {
        "zed" => Some(EditorSpec {
            cli: "zed",
            macos_app: "Zed",
            extra_cli_paths: &[
                "/usr/local/bin/zed",
                "/opt/homebrew/bin/zed",
                "/Applications/Zed.app/Contents/MacOS/cli",
            ],
        }),
        "cursor" => Some(EditorSpec {
            cli: "cursor",
            macos_app: "Cursor",
            extra_cli_paths: &[
                "/usr/local/bin/cursor",
                "/opt/homebrew/bin/cursor",
                "/Applications/Cursor.app/Contents/Resources/app/bin/cursor",
            ],
        }),
        "vs code" | "vscode" | "code" | "visual studio code" => Some(EditorSpec {
            cli: "code",
            macos_app: "Visual Studio Code",
            extra_cli_paths: &[
                "/usr/local/bin/code",
                "/opt/homebrew/bin/code",
                "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
            ],
        }),
        _ => None,
    }
}

fn find_cli(cli: &str, extra_paths: &[&str]) -> Option<PathBuf> {
    if let Ok(path) = which::which(cli) {
        return Some(path);
    }
    for candidate in extra_paths {
        let p = PathBuf::from(candidate);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

pub fn open_in_editor(path: &str, editor: &str) -> Result<String> {
    let target = expand_tilde(path);
    if !target.exists() {
        bail!("目标路径不存在：{}", target.display());
    }

    if let Some(spec) = lookup_editor_spec(editor) {
        if let Some(bin) = find_cli(spec.cli, spec.extra_cli_paths) {
            Command::new(&bin)
                .arg(&target)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| {
                    format!("launch {} ({}) for {}", spec.cli, bin.display(), target.display())
                })?;
            return Ok(format!(
                "已通过 {} ({}) 打开 {}",
                spec.cli,
                bin.display(),
                target.display()
            ));
        }

        #[cfg(target_os = "macos")]
        {
            let out = Command::new("open")
                .arg("-a")
                .arg(spec.macos_app)
                .arg(&target)
                .output()
                .with_context(|| format!("run open -a \"{}\"", spec.macos_app))?;
            if out.status.success() {
                return Ok(format!(
                    "已通过 macOS `open -a \"{}\"` 打开 {}",
                    spec.macos_app,
                    target.display()
                ));
            }
            let stderr = String::from_utf8_lossy(&out.stderr);
            bail!(
                "未找到 `{}` CLI，且 macOS `open -a \"{}\"` 启动失败：{}",
                spec.cli,
                spec.macos_app,
                stderr.trim()
            );
        }

        #[cfg(not(target_os = "macos"))]
        {
            bail!(
                "未在 PATH 中找到 `{}` CLI，请先安装 {} 并将其命令行工具加入 PATH。",
                spec.cli,
                editor
            );
        }
    }

    // Custom editor binary fallback
    let custom_cli = editor.trim();
    if custom_cli.is_empty() {
        bail!("外部编辑器名称不能为空");
    }
    let bin = which::which(custom_cli)
        .with_context(|| format!("未找到外部编辑器可执行文件：`{custom_cli}`"))?;
    Command::new(&bin)
        .arg(&target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("spawn custom editor {}", bin.display()))?;
    Ok(format!("已通过 {} 打开 {}", bin.display(), target.display()))
}
