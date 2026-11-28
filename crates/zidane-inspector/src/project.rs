//! Project paths are resolved once, before worker threads start.
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

static PROJECT: OnceLock<Project> = OnceLock::new();

#[derive(Clone, Debug)]
pub struct Project {
    pub root: PathBuf,
    pub stock: PathBuf,
    pub parts: PathBuf,
    pub requests: PathBuf,
    pub views: PathBuf,
    pub exports: PathBuf,
    pub goldens: Option<PathBuf>,
    pub game_root: Option<PathBuf>,
    pub portable: bool,
}

impl Project {
    pub fn load(root: &Path) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|e| format!("project {}: {e}; choose an existing folder", root.display()))?;
        if !root.is_dir() { return Err("the project must be a folder".into()); }
        let file = root.join("gaw-project.json");
        let config: Value = if file.exists() {
            serde_json::from_slice(&std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?)
                .map_err(|e| format!("{}: {e}", file.display()))?
        } else { json!({}) };
        let object = config.as_object().ok_or("gaw-project.json must be a JSON object")?;
        for (key, value) in object {
            if !["stock", "parts", "goldens", "game_root"].contains(&key.as_str()) {
                return Err(format!("gaw-project.json: unknown setting {key}"));
            }
            if !value.as_str().is_some_and(|s| !s.trim().is_empty()) {
                return Err(format!("gaw-project.json: {key} must be a nonempty path string"));
            }
        }
        let path = |key: &str, default: &str| -> PathBuf {
            let p = Path::new(config[key].as_str().unwrap_or(default));
            if p.is_absolute() { p.to_path_buf() } else { root.join(p) }
        };
        let result = Self {
            stock: path("stock", "stock.glb"), parts: path("parts", "parts"),
            requests: root.join("requests"), views: root.join("views/saved-views.json"),
            exports: root.join("exports"),
            goldens: config.get("goldens").map(|_| path("goldens", "goldens")),
            game_root: config.get("game_root").map(|_| path("game_root", "")),
            root, portable: true,
        };
        // A project selected inside an installed game is not an exemption from game protection.
        result.ensure_not_game(&result.root)?;
        Ok(result)
    }

    pub fn json(&self) -> Value {
        json!({"root": self.root, "stock": self.stock, "parts": self.parts,
            "requests": self.requests, "views": self.views, "exports": self.exports,
            "goldens": self.goldens, "game_root": self.game_root, "portable": self.portable})
    }

    pub fn ensure_not_game(&self, output: &Path) -> Result<PathBuf, String> {
        let full = resolved(output)?;
        for game in self.game_root.iter().map(PathBuf::as_path).chain(full.ancestors().filter(|folder| {
            folder.join("FF9.exe").is_file() || folder.join("x64/FF9.exe").is_file()
        })) {
            let game = resolved(game)?;
            if within(&full, &game) && !within(&full, &game.join("Modding")) {
                return Err(format!("{} is in the installed game; choose a project outside it or under Modding", output.display()));
            }
        }
        Ok(full)
    }

    pub fn check_new_glb(&self, output: &Path, require_project: bool) -> Result<PathBuf, String> {
        if output.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref() != Some("glb") {
            return Err("the new file must end in .glb".into());
        }
        // symlink_metadata also catches dangling links, which must never be overwritten.
        if std::fs::symlink_metadata(output).is_ok() {
            return Err(format!("{} already exists; choose a new name", output.display()));
        }
        let full = self.ensure_not_game(output)?;
        if require_project && !within(&full, &resolved(&self.root)?) {
            return Err(format!("{} is outside the project folder {}", output.display(), self.root.display()));
        }
        let parent = full.parent().ok_or("output has no parent folder")?;
        if !parent.is_dir() { return Err(format!("{}: output folder does not exist", parent.display())); }
        Ok(full)
    }
}

/// Resolve existing ancestors before testing containment, including directory junctions.
pub fn resolved(path: &Path) -> Result<PathBuf, String> {
    let absolute = if path.is_absolute() { path.to_path_buf() } else {
        std::env::current_dir().map_err(|e| e.to_string())?.join(path)
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {},
            Component::ParentDir => { out.pop(); },
            _ => {
                out.push(component.as_os_str());
                if std::fs::symlink_metadata(&out).is_ok() {
                    out = out.canonicalize().map_err(|e| format!("{}: {e}", out.display()))?;
                }
            }
        }
    }
    Ok(out)
}

pub(crate) fn within(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        lower(path).starts_with(lower(root))
    }
    #[cfg(not(windows))]
    { path.starts_with(root) }
}

pub fn get() -> &'static Project {
    PROJECT.get().expect("project initialized before command dispatch")
}

/// Atomically reserve a new output name; a file created after validation is still protected.
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    file.write_all(bytes).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn initialize(arguments: &mut Vec<String>) -> Result<(), String> {
    let mut root: Option<PathBuf> = None;
    let mut clean = Vec::new();
    let mut it = arguments.iter();
    while let Some(arg) = it.next() {
        let selected = if arg == "--project" {
            Some(it.next().filter(|s| !s.starts_with("--")).ok_or("--project requires a folder")?.as_str())
        } else { arg.strip_prefix("--project=") };
        if let Some(value) = selected {
            if root.is_some() { return Err("--project may only be given once".into()); }
            if value.is_empty() { return Err("--project requires a folder".into()); }
            root = Some(PathBuf::from(value));
        } else { clean.push(arg.clone()); }
    }
    let root = root.or_else(|| std::env::var_os("GAW_PROJECT").map(PathBuf::from));
    let project = match root {
        Some(p) => Project::load(&p)?,
        None => Project::load(&std::env::current_dir().map_err(|e| e.to_string())?)?,
    };
    if project.portable {
        // Set once before starting GUI workers; subprocesses use exactly this project.
        std::env::set_var("GAW_PROJECT", &project.root);
    }
    PROJECT.set(project).map_err(|_| "project already initialized".to_string())?;
    *arguments = clean;
    Ok(())
}
