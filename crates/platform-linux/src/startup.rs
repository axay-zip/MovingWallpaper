//! Starting with the computer: a file in the desktop's autostart folder. The
//! person sees it in their desktop's settings and can turn it off there.
//! Desktops as small as Sway read the folder only with extra help.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::{fs, io};

/// A program's path the way an `Exec=` line needs it.
fn quoted(program: &str) -> String {
    let mut out = String::from("\"");
    for c in program.chars() {
        match c {
            // Once for the quotes, and once more for the file itself.
            '"' | '`' | '$' => out.extend(["\\\\", c.encode_utf8(&mut [0; 4])]),
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn entry(name: &str, program: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec={} --background\nTryExec={}\n\
         NoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
        quoted(program),
        // Nothing is started, and nobody is told off, once the app is gone.
        program.replace('\\', "\\\\")
    )
}

/// The desktop's own way to say that the person turned it off.
fn turned_off(entry: &str) -> bool {
    let mut lines = entry.lines().map(|l| l.replace(' ', ""));
    lines.any(|l| l == "Hidden=true" || l == "X-GNOME-Autostart-enabled=false")
}

fn file(config: &Path, identifier: &str) -> PathBuf {
    config
        .join("autostart")
        .join(format!("{identifier}.desktop"))
}

/// `config`: the person's folder for settings, such as `~/.config`.
pub fn set_start_with_computer(
    config: &Path,
    (name, identifier): (&str, &str),
    program: &Path,
    on: bool,
) -> io::Result<()> {
    let file = file(config, identifier);
    if !on {
        return match fs::remove_file(file) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let now = fs::read_to_string(&file).unwrap_or_default();
    let program = program.to_str().filter(|p| !p.contains(['\n', '\r']));
    let program = program.ok_or(ErrorKind::InvalidInput)?;
    let wanted = entry(name, program);
    if now == wanted || turned_off(&now) {
        return Ok(());
    }
    fs::create_dir_all(config.join("autostart"))?;
    fs::write(file, wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: (&str, &str) = ("Example App", "app.example");

    #[test]
    fn a_program_in_any_folder() {
        assert_eq!(quoted("/usr/bin/core-app"), "\"/usr/bin/core-app\"");
        assert_eq!(quoted("/a b/100%/x"), "\"/a b/100%%/x\"");
        assert_eq!(quoted("/$a\\b"), r#""/\\$a\\\\b""#);
    }

    #[test]
    fn on_and_off() {
        let dir = std::env::temp_dir().join(format!("mw-autostart-{}", std::process::id()));
        let file = file(&dir, APP.1);
        let set = |on| set_start_with_computer(&dir, APP, Path::new("/opt/app"), on);
        set(false).unwrap();
        set(true).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("\nExec=\"/opt/app\" --background\n"),
            "{text}"
        );
        // Turned off in the desktop's settings: that stays.
        let off = format!("{text}Hidden=true\n");
        fs::write(&file, &off).unwrap();
        set(true).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), off);
        set(false).unwrap();
        assert!(!file.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
