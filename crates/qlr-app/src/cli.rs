//! 命令行解析（一次性预览模式）。
//!
//! 用法：`FilePreview.exe <文件路径> [--pin] [--top]`
//!
//! 改造说明：原版是常驻后台 + 全局热键 + 托盘 + 单实例转发，命令行只是"向常驻实例发请求"。
//! 现在改为**一次性工具**：启动即预览指定文件，窗口关闭进程即退出；快捷键与触发交给外部脚本管理器。
//! 因此这里不再有 --quit/--show/--hide/--ping/--settings 等发往常驻实例的动作。

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// 预览单个文件。`pin` = 固定窗口（映射到项目现有的「阻止关闭」能力，Esc/空格不会误关，× 仍可关闭）；
    /// `top` = 强制窗口始终置顶。
    Preview {
        path: String,
        pin: bool,
        top: bool,
    },
    Help,
    Version,
    /// 参数非法（未知开关、缺文件路径、多个路径等）。`run()` 会写日志并以非零码退出、不建窗口。
    Invalid(String),
}

pub fn usage() -> &'static str {
    "FilePreview（一次性预览模式）

用法：
  FilePreview.exe <文件路径> [--pin] [--top]

参数：
  文件路径    要预览的单个文件（或文件夹、压缩包）；相对路径按当前目录转成绝对路径
  --pin       固定窗口：映射到现有「阻止关闭」能力（Esc/空格关不掉，顶栏 × 仍可关闭）
  --top       窗口始终置顶（覆盖配置里的 topmost）
  -h, --help  显示本帮助（有终端时输出到终端，否则写入日志）
  -v, --version  显示版本（有终端时输出到终端，否则写入日志）

说明：
  · 启动即预览，关闭预览窗口后进程退出；不会常驻后台、不装全局键盘钩子、不加托盘、不做单实例转发。
  · 本程序是 GUI 子系统（无控制台），错误与关键事件追加写入 %TEMP%\\FilePreview.log。"
}

pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Command {
    let mut path: Option<String> = None;
    let mut pin = false;
    let mut top = false;

    for arg in args {
        match arg.as_str() {
            "-h" | "--help" | "/?" => return Command::Help,
            "-v" | "--version" => return Command::Version,
            "--pin" => pin = true,
            "--top" => top = true,
            // 未知开关一律报错：这是哑工具，拼错参数不能悄悄当成"没有参数"或忽略。
            other if other.starts_with('-') => {
                return Command::Invalid(format!("未知参数：{other}"));
            }
            other => {
                if other.is_empty() {
                    return Command::Invalid("文件路径为空".to_string());
                }
                if path.is_some() {
                    return Command::Invalid(format!(
                        "一次只接受单个文件路径（多余参数：{other}）"
                    ));
                }
                path = Some(absolutize(other));
            }
        }
    }

    match path {
        Some(p) => Command::Preview { path: p, pin, top },
        None => Command::Invalid("缺少文件路径".to_string()),
    }
}

/// 把用户给的相对路径转成绝对路径（拿不到就原样返回）。
fn absolutize(path: &str) -> String {
    let p = std::path::Path::new(path);
    if p.is_absolute() {
        return path.to_owned();
    }
    std::path::absolute(p)
        .map(|abs| abs.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Command {
        parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn no_args_is_invalid() {
        assert!(matches!(p(&[]), Command::Invalid(_)));
    }

    #[test]
    fn single_path_is_preview() {
        let got = p(&[r"C:\tmp\a.png"]);
        assert_eq!(
            got,
            Command::Preview {
                path: r"C:\tmp\a.png".to_string(),
                pin: false,
                top: false,
            }
        );
    }

    #[test]
    fn optional_flags_are_parsed() {
        assert_eq!(
            p(&[r"C:\a.pdf", "--pin", "--top"]),
            Command::Preview {
                path: r"C:\a.pdf".to_string(),
                pin: true,
                top: true,
            }
        );
        assert_eq!(
            p(&["--top", r"C:\a.pdf"]),
            Command::Preview {
                path: r"C:\a.pdf".to_string(),
                pin: false,
                top: true,
            }
        );
    }

    #[test]
    fn multiple_paths_are_rejected() {
        assert!(matches!(
            p(&[r"C:\a.txt", r"C:\b.txt"]),
            Command::Invalid(_)
        ));
    }

    #[test]
    fn unknown_switch_is_rejected() {
        assert!(matches!(
            p(&["--nonsense", r"C:\b.txt"]),
            Command::Invalid(_)
        ));
        assert!(matches!(p(&["--quit"]), Command::Invalid(_)));
    }

    #[test]
    fn help_and_version_short_circuit() {
        assert_eq!(p(&["-h"]), Command::Help);
        assert_eq!(p(&["--version"]), Command::Version);
        assert_eq!(p(&[r"C:\a.txt", "--help"]), Command::Help);
    }

    #[test]
    fn relative_path_is_absolutized() {
        match p(&["a.txt"]) {
            Command::Preview { path, .. } => assert!(std::path::Path::new(&path).is_absolute()),
            other => panic!("应解析为 Preview，实际 {other:?}"),
        }
    }
}
