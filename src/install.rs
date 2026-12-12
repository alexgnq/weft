//! `rexo install` and `rexo uninstall`: put the ⌘⇧O action (lua/orchestrator.lua, built into
//! the binary) beside Rex's init.lua, and the line that loads it into init.lua.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

const LUA: &str = include_str!("../lua/orchestrator.lua");
const MARK: &str = "-- Weft (added by rexo install; rexo uninstall removes it)";
const OLD_MARK: &str = "-- Mission control (added by rexo install; rexo uninstall removes it)";
const OLD_HEADER: &str = "-- Opens mission control (the rexo TUI) beside the focused pane, or goes to it when it's open.";
const REQUIRE: &str = "require(\"orchestrator\")";

/// Rex's init.lua: REX_CONFIG, else $XDG_CONFIG_HOME/rex/init.lua, else ~/.config/rex/init.lua.
pub fn init_file() -> PathBuf {
    if let Ok(p) = std::env::var("REX_CONFIG") {
        return PathBuf::from(p);
    }
    let base = std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| crate::settings::home().join(".config"));
    base.join("rex/init.lua")
}

fn lua_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Ours: a file (or a link to one) that is some version of lua/orchestrator.lua.
fn is_ours(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| t.lines().next() == LUA.lines().next() || t.lines().next() == Some(OLD_HEADER))
}

/// Writes orchestrator.lua beside `init` and makes `init` load it with `bin`. Returns what it did.
pub fn install(init: &Path, bin: &Path) -> Result<Vec<String>> {
    let dir = init.parent().context("init.lua has no folder")?;
    std::fs::create_dir_all(dir)?;
    let lua = dir.join("orchestrator.lua");
    let mut done = Vec::new();
    if lua.symlink_metadata().is_ok() {
        if !is_ours(&lua) {
            bail!("{} exists and isn't Weft's: move it away, then run rexo install again", lua.display());
        }
        // Remove first: writing through a link would change the file it points to.
        std::fs::remove_file(&lua)?;
    }
    std::fs::write(&lua, LUA)?;
    done.push(format!("wrote {}", lua.display()));

    let text = std::fs::read_to_string(init).unwrap_or_default();
    let line = format!("require(\"orchestrator\").setup{{ bin = {} }}", lua_string(&bin.to_string_lossy()));
    if text.contains(MARK) || text.contains(OLD_MARK) {
        let new = strip(&text);
        std::fs::write(init, append(&new, &line))?;
        done.push(format!("updated the line in {}", init.display()));
    } else if text.contains(REQUIRE) {
        done.push(format!("{} already loads orchestrator; left as it is (it can pass bin = {})", init.display(), lua_string(&bin.to_string_lossy())));
    } else {
        std::fs::write(init, append(&text, &line))?;
        done.push(format!("added the line to {}", init.display()));
    }
    Ok(done)
}

/// Undoes `install`: removes our orchestrator.lua and the line install added.
pub fn uninstall(init: &Path) -> Result<Vec<String>> {
    let mut done = Vec::new();
    let lua = init.parent().map(|d| d.join("orchestrator.lua"));
    if let Some(lua) = lua.filter(|l| l.symlink_metadata().is_ok()) {
        if is_ours(&lua) {
            std::fs::remove_file(&lua)?;
            done.push(format!("removed {}", lua.display()));
        } else {
            done.push(format!("left {}: it isn't Weft's", lua.display()));
        }
    }
    let text = std::fs::read_to_string(init).unwrap_or_default();
    if text.contains(MARK) || text.contains(OLD_MARK) {
        std::fs::write(init, strip(&text))?;
        done.push(format!("removed the line from {}", init.display()));
    } else if text.contains(REQUIRE) {
        done.push(format!("{} still loads orchestrator on a line rexo install didn't add: remove it by hand", init.display()));
    }
    Ok(done)
}

fn append(text: &str, line: &str) -> String {
    let mut out = text.trim_end_matches('\n').to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&format!("{MARK}\n{line}\n"));
    out
}

/// `text` without the marker and the line after it, and the blank line install put before them.
fn strip(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if matches!(lines[i], MARK | OLD_MARK) {
            if out.last().is_some_and(|l| l.is_empty()) {
                out.pop();
            }
            i += 2;
            continue;
        }
        out.push(lines[i]);
        i += 1;
    }
    let mut s = out.join("\n");
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rexo-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn upgrades_the_previous_palette_action_in_place() {
        let d = scratch("upgrade");
        let init = d.join("init.lua");
        std::fs::write(&init, format!("-- keep\n\n{OLD_MARK}\n{REQUIRE}.setup{{}}\n")).unwrap();
        std::fs::write(d.join("orchestrator.lua"), OLD_HEADER).unwrap();
        install(&init, Path::new("/opt/bin/rexo")).unwrap();
        let text = std::fs::read_to_string(&init).unwrap();
        assert_eq!(text.matches(REQUIRE).count(), 1);
        assert!(text.contains(MARK));
        uninstall(&init).unwrap();
        assert_eq!(std::fs::read_to_string(&init).unwrap(), "-- keep\n");
    }

    #[test]
    fn installs_once_and_uninstalls_back_to_the_original() {
        let d = scratch("roundtrip");
        let init = d.join("init.lua");
        let before = "rex.bind(\"cmd+t\", \"new_tab\")\n";
        std::fs::write(&init, before).unwrap();
        install(&init, Path::new("/opt/bin/rexo")).unwrap();
        install(&init, Path::new("/opt/new \"bin\"/rexo")).unwrap();
        let text = std::fs::read_to_string(&init).unwrap();
        assert_eq!(text.matches(REQUIRE).count(), 1, "{text}");
        assert!(text.contains(r#"setup{ bin = "/opt/new \"bin\"/rexo" }"#), "{text}");
        assert_eq!(std::fs::read_to_string(d.join("orchestrator.lua")).unwrap(), LUA);
        uninstall(&init).unwrap();
        assert_eq!(std::fs::read_to_string(&init).unwrap(), before);
        assert!(!d.join("orchestrator.lua").exists());
    }

    #[test]
    fn works_without_an_init_file() {
        let d = scratch("fresh");
        let init = d.join("rex/init.lua");
        install(&init, Path::new("/opt/bin/rexo")).unwrap();
        assert!(std::fs::read_to_string(&init).unwrap().starts_with(MARK));
        uninstall(&init).unwrap();
        assert_eq!(std::fs::read_to_string(&init).unwrap(), "");
    }

    #[cfg(unix)]
    #[test]
    fn leaves_a_hand_written_setup_and_never_writes_through_a_link() {
        let d = scratch("link");
        let repo_lua = d.join("repo-orchestrator.lua");
        let old = format!("{}\n-- an older checkout\n", LUA.lines().next().unwrap());
        std::fs::write(&repo_lua, &old).unwrap();
        std::os::unix::fs::symlink(&repo_lua, d.join("orchestrator.lua")).unwrap();
        let init = d.join("init.lua");
        let mine = "require(\"orchestrator\").setup{ root = \"~/code/rex-orchestrator\" }\n";
        std::fs::write(&init, mine).unwrap();
        let did = install(&init, Path::new("/opt/bin/rexo")).unwrap();
        assert_eq!(std::fs::read_to_string(&repo_lua).unwrap(), old, "the link's target is untouched");
        assert_eq!(std::fs::read_to_string(&init).unwrap(), mine);
        assert!(did.iter().any(|l| l.contains("already loads")), "{did:?}");
    }

    #[test]
    fn refuses_to_replace_someone_elses_orchestrator_lua() {
        let d = scratch("foreign");
        std::fs::write(d.join("orchestrator.lua"), "-- something else\n").unwrap();
        assert!(install(&d.join("init.lua"), Path::new("/opt/bin/rexo")).is_err());
        uninstall(&d.join("init.lua")).unwrap();
        assert!(d.join("orchestrator.lua").exists());
    }
}
