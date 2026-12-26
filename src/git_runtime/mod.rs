//! Git Runtime module
//!
//! Implements repo-as-room loading via cocapn protocol with fleet-wide discovery.

use anyhow::Result;
use serde::Deserialize;
use std::path::Path;
use std::process::Command;

/// Fleet index entry from the Agora's plato-index.yaml
#[derive(Debug, Clone, Deserialize)]
pub struct FleetRoom {
    pub repo: String,
    #[serde(rename = "type")]
    pub room_type: String,
    pub agents: Vec<String>,
    pub constraints: Vec<String>,
}

/// Fleet index from the Agora meta-repo
#[derive(Debug, Clone, Deserialize)]
pub struct FleetIndex {
    pub rooms: Vec<FleetRoom>,
}

/// A git repository representing a room in Plato
#[derive(Debug, Clone)]
pub struct Repo {
    pub name: String,
    pub path: String,
    pub remote: String,
}

/// A folder of your own, not a shared one: `.plato/workspace` in your home
/// folder, or in the current folder if there is no home.
fn default_workspace() -> String {
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    format!("{}/.plato/workspace", home.as_deref().unwrap_or("."))
}

/// A room name is one plain folder name.
fn check_room(name: &str) -> Result<()> {
    let plain = !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(['-', '.'])
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    anyhow::ensure!(plain, "not a room name: {name:?}");
    Ok(())
}

fn git(args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "git failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// Update an existing clone. A plain folder is not a clone.
fn pull(path: &str) -> Result<()> {
    anyhow::ensure!(
        Path::new(path).join(".git").is_dir(),
        "{path} is not a git clone"
    );
    git(&["-C", path, "pull", "--ff-only"])
}

/// Read a file of a clone. `None` if the clone has no such file. A link that
/// leads out of the clone is an error.
fn read_inside(root: &str, file: &str) -> Result<Option<String>> {
    let root = Path::new(root).canonicalize()?;
    let path = root.join(file);
    if path.symlink_metadata().is_err() {
        return Ok(None);
    }
    let path = path.canonicalize()?;
    anyhow::ensure!(path.starts_with(&root), "{file} leads out of the folder");
    Ok(Some(std::fs::read_to_string(path)?))
}

/// Git Runtime - handles git operations for Plato
pub struct GitRuntime {
    workspace: String,
    agora_path: Option<String>,
    fleet_index: Option<FleetIndex>,
}

impl GitRuntime {
    pub async fn new() -> Result<Self> {
        Ok(Self {
            workspace: default_workspace(),
            agora_path: None,
            fleet_index: None,
        })
    }

    /// Use another folder for room checkouts.
    pub fn with_workspace(mut self, workspace: impl Into<String>) -> Self {
        self.workspace = workspace.into();
        self
    }

    /// Join the fleet by checking out the Agora (meta-repo) and loading the fleet index
    pub async fn join_fleet(&mut self, agora_remote: &str) -> Result<()> {
        anyhow::ensure!(
            agora_remote.starts_with("https://") || agora_remote.starts_with("ssh://"),
            "the Agora address must start with https:// or ssh://"
        );
        let agora_path = format!("{}/agora", self.workspace);

        // Check if Agora exists locally, clone or pull
        if Path::new(&agora_path).exists() {
            pull(&agora_path)?;
        } else {
            git(&["clone", "--", agora_remote, &agora_path])?;
        }

        // Load and parse the fleet index
        if let Some(index_content) = read_inside(&agora_path, "plato-index.yaml")? {
            let fleet_index: FleetIndex = serde_yaml::from_str(&index_content)?;
            tracing::info!("Loaded fleet index with {} rooms", fleet_index.rooms.len());
            self.fleet_index = Some(fleet_index);
        } else {
            tracing::warn!("Agora missing plato-index.yaml, fleet discovery disabled");
        }

        self.agora_path = Some(agora_path);
        Ok(())
    }

    /// List all available rooms in the fleet
    pub async fn list_fleet_rooms(&self) -> Result<&[FleetRoom]> {
        match &self.fleet_index {
            Some(index) => Ok(&index.rooms),
            None => Err(anyhow::anyhow!(
                "Not joined to a fleet, call join_fleet first"
            )),
        }
    }

    /// Checkout/fetch a room repo by name, using fleet index if available
    pub async fn checkout(&self, room: &str) -> Result<Repo> {
        check_room(room)?;

        // Try to find the room in the fleet index first
        let remote = if let Some(index) = &self.fleet_index {
            index
                .rooms
                .iter()
                .find(|r| r.repo.ends_with(&format!("/{}", room)) || r.repo == room)
                .map(|r| format!("https://{}.git", r.repo))
                .unwrap_or_else(|| format!("https://github.com/SuperInstance/{}.git", room))
        } else {
            format!("https://github.com/SuperInstance/{}.git", room)
        };

        let repo_path = format!("{}/{}", self.workspace, room);

        // Pull if the room is here already, otherwise clone it.
        if Path::new(&repo_path).exists() {
            pull(&repo_path)?;
        } else {
            git(&["clone", "--", &remote, &repo_path])?;
        }

        Ok(Repo {
            name: room.to_string(),
            path: repo_path,
            remote,
        })
    }

    /// Get the room's constraint file
    pub async fn get_constraints(&self, repo: &Repo) -> Result<String> {
        Ok(read_inside(&repo.path, ".plato/CONSTRAINTS.yaml")?
            // The room has no constraint file.
            .unwrap_or_else(|| "constraints: []".to_string()))
    }

    /// Get room description from ROOM.md
    pub async fn get_room_description(&self, repo: &Repo) -> Result<String> {
        Ok(read_inside(&repo.path, "ROOM.md")?
            .unwrap_or_else(|| format!("# {}\n\nA room in the Plato MUD.", repo.name)))
    }
}
