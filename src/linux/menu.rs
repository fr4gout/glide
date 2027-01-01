//! Per-user installation from the portable Linux build.
use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const DESKTOP: &str = include_str!("../../installer/glide.desktop.in");
const ICON: &[u8] = include_bytes!("../../ui/icon.png");

pub struct Menu {
    directory: PathBuf,
    entry: PathBuf,
}

impl Menu {
    pub fn new() -> io::Result<Self> {
        let home = env::home_dir().filter(|p| p.is_absolute()).ok_or_else(|| io::Error::other("Missing home directory"))?;
        let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".local/share"));
        Ok(Self { directory: home.join(".local/lib/glide-cursor"), entry: data.join("applications/io.github.fr4gout.Glide.desktop") })
    }

    pub fn panel(&self) -> PathBuf {
        self.directory.join("GlidePanel")
    }

    pub fn install(&self, source: &Path) -> io::Result<()> {
        let panel = self.panel();
        let icon = self.directory.join("icon.png");
        let exec = quote_exec(&panel)?;
        // GLib checks the executable before expanding %% field codes.
        let prefix = if exec.contains('%') { "env " } else { "" };
        let icon_path = path_text(&icon)?.replace('\\', "\\\\");
        let entry = format!("{DESKTOP}Exec={prefix}\"{exec}\"\nIcon={icon_path}\n");
        let engine = fs::read(source.with_file_name("Glide"))?;
        let launcher = fs::read(source)?;
        fs::create_dir_all(&self.directory)?;
        fs::create_dir_all(self.entry.parent().unwrap())?;
        // Publish the menu entry last. The extracted folder can then be deleted.
        replace(&self.directory.join("Glide"), &engine, 0o755)?;
        replace(&panel, &launcher, 0o755)?;
        replace(&icon, ICON, 0o644)?;
        replace(&self.entry, entry.as_bytes(), 0o644)?;
        println!("Installed {}", self.entry.display());
        Ok(())
    }

    pub fn uninstall(&self) -> io::Result<()> {
        for path in [&self.entry, &self.panel(), &self.directory.join("Glide"), &self.directory.join("icon.png")] {
            if let Err(e) = fs::remove_file(path)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        if let Err(e) = fs::remove_dir(&self.directory)
            && !matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty)
        {
            return Err(e);
        }
        println!("Removed Glide from the applications menu. Settings were kept.");
        Ok(())
    }
}

fn path_text(path: &Path) -> io::Result<&str> {
    path.to_str().filter(|s| !s.contains(['\r', '\n'])).ok_or_else(|| io::Error::other("Invalid path for a desktop entry"))
}

// Desktop entries decode string escapes before parsing double-quoted Exec arguments.
fn quote_exec(path: &Path) -> io::Result<String> {
    let mut quoted = String::new();
    for ch in path_text(path)?.chars() {
        match ch {
            '%' => quoted.push('%'),
            '\\' | '"' | '$' | '`' => quoted.push('\\'),
            _ => {}
        }
        quoted.push(ch);
    }
    Ok(quoted.replace('\\', "\\\\"))
}

// Renaming also allows updating a binary that's currently running.
fn replace(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = File::create_new(&tmp)?;
    let result =
        file.write_all(bytes).and_then(|_| file.set_permissions(fs::Permissions::from_mode(mode))).and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
