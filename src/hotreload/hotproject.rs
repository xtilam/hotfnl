//! Hot-project scaffolding: generates the Cargo project, builds it, and holds path and
//! rebuild logic for the hot-reload machinery.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env::args, path::PathBuf};

use crate::hotreload::fs_utils::clean_path;
use crate::{
  HotLib,
  hotreload::{
    files,
    fs_utils::{bin_name, write_file},
  },
};

/// Metadata describing the generated hot project and how it maps to the user's project.
#[derive(Default, Serialize, Deserialize, Debug, Clone)]
pub struct HotProject {
  /// Root directory of the user's crate.
  pub root_dir: PathBuf,
  /// Directory where the generated hot project lives.
  pub hot_dir: PathBuf,
  /// Absolute path to the user's main source file.
  pub src_path: PathBuf,
  /// The workspace root directory.
  pub workspace_dir: PathBuf,
  /// Cargo target directory root, resolved at compile time.
  #[serde(default)]
  pub target_dir: PathBuf,
  /// Path to the user's application binary.
  pub bin_path: PathBuf,
  /// Whether the user's crate is part of a Cargo workspace.
  pub is_workspace: bool,
  /// Custom arguments passed to the hot project build command.
  pub custom_args: Vec<String>,
  /// re_export prefix
  pub re_export: String,
}

/// Persisted state of the hot project, written to disk between runs.
#[derive(Default, Serialize, Deserialize, Debug, Clone)]
pub struct HotProjectStoreData {
  pub project: HotProject,
  pub watch_src: BTreeMap<PathBuf, bool>,
}

impl HotProject {
  /// Computes the project layout from the crate root, source path, workspace root, and
  /// Cargo target directory resolved by the proc macro at compile time.
  pub fn config(
    &mut self,
    root_dir: String,
    src_path: String,
    workspace_dir: String,
    target_dir: String,
  ) {
    let mut bin_path = std::env::current_exe().expect("No current exe path");
    let mut name = bin_name(&bin_path);
    if name.starts_with("hotfnl_") {
      name = name.strip_prefix("hotfnl_").unwrap().to_string();
      bin_path = bin_path.parent().unwrap().join(name.clone());
    }
    self.root_dir = PathBuf::from(root_dir);
    self.workspace_dir = PathBuf::from(workspace_dir);
    self.target_dir = PathBuf::from(target_dir);
    self.hot_dir = self.target_dir.join(format!("hotfnl/{}", name));
    let src_path = PathBuf::from(src_path);
    self.src_path = if src_path.is_absolute() {
      src_path
    } else {
      self.workspace_dir.join(src_path)
    };
    self.bin_path = bin_path;
    self.is_workspace = self.root_dir != self.workspace_dir;
  }
  /// Rewrites the workspace `Cargo.toml` used by the hot project, renaming the package
  /// and rewriting path dependencies to be absolute.
  pub fn write_cargo_workspace(&self) -> Result<()> {
    use toml::{Value, from_str};
    let mut cargo: Value = {
      let content = std::fs::read_to_string(self.workspace_dir.join("Cargo.toml"))?;
      from_str(&content).unwrap()
    };

    if let Some(t) = cargo.as_table_mut() {
      t.remove("lib");
      t.remove("bin");
      if let Some(v) = t.get_mut("package").and_then(|v| v.as_table_mut()) {
        // The original `default-run` target no longer exists in the hot project.
        v.remove("default-run");
        let name = v.get("name");
        v.insert(
          "name".into(),
          format!("hotfnl_{}", name.unwrap().as_str().unwrap()).into(),
        );
      }
    };

    if let Some(v) = cargo
      .get_mut("workspace")
      .and_then(|v| v.get_mut("members"))
      && v.is_array()
    {
      *v = toml::Value::Array(vec![format!("./{}", files::bin_name(self)).into()]);
    };

    if let Some(v) = cargo.get_mut("workspace")
      && let Some(v) = v.get_mut("dependencies")
      && let Some(v) = v.as_table_mut()
    {
      v.iter_mut().for_each(|item| {
        if let Some(v) = item.1.get_mut("path")
          && v.is_str()
        {
          *v = toml::Value::String(
            clean_path(self.workspace_dir.join(v.as_str().unwrap()).as_path())
              .to_string_lossy()
              .to_string(),
          )
        }
      });
    };

    if let Some(v) = cargo.get_mut("dependencies")
      && let Some(v) = v.as_table_mut()
    {
      v.iter_mut().for_each(|item| {
        item.1.get_mut("path").and_then(|v| {
          v.is_str().then(|| {
            *v = toml::Value::String(
              clean_path(self.workspace_dir.join(v.as_str().unwrap()).as_path())
                .to_string_lossy()
                .to_string(),
            )
          })
        });
      })
    };
    write_file(
      &files::workspace::cargo_toml(self),
      toml::to_string(&cargo)?.as_str(),
    )?;
    write_file(
      &files::workspace::main_rs(self),
      "fn main() { println!(\"Hello, world!\"); }",
    )?;
    Ok(())
  }
  /// Rewrites the user's `Cargo.toml` for the hot project: it configures the crate to
  /// build both the hot binary and the dynamic library, injects the wrapper binary, and
  /// rewrites path dependencies to be absolute.
  pub fn write_cargo_toml(&self) -> Result<()> {
    use toml::{Value, from_str, map::Map};
    let mut cargo: Value = {
      let content = std::fs::read_to_string(self.root_dir.join("Cargo.toml"))?;
      from_str(&content).unwrap()
    };
    if let Some(v) = cargo.get_mut("dependencies")
      && let Some(v) = v.as_table_mut()
    {
      v.iter_mut().for_each(|item| {
        item.1.get_mut("path").and_then(|v| {
          v.is_str().then(|| {
            *v = toml::Value::String(
              clean_path(self.root_dir.join(v.as_str().unwrap()).as_path())
                .to_string_lossy()
                .to_string(),
            )
          })
        });
      })
    };

    if let Some(v) = cargo
      .get_mut("workspace")
      .and_then(|v| v.get_mut("dependencies"))
      .and_then(|v| v.as_table_mut())
    {
      v.iter_mut().for_each(|item| {
        item.1.get_mut("path").and_then(|v| {
          v.is_str().then(|| {
            *v = toml::Value::String(
              clean_path(self.root_dir.join(v.as_str().unwrap()).as_path())
                .to_string_lossy()
                .to_string(),
            )
          })
        });
      })
    };
    cargo
      .get_mut("workspace")
      .and_then(|v| v.get_mut("members"))
      .and_then(|v| v.is_array().then(|| *v = toml::Value::Array(vec![])));

    let build_rs_path = self.root_dir.join("build.rs");

    if let Some(t) = cargo.as_table_mut() {
      if let Some(v) = t.get_mut("package").and_then(|v| v.as_table_mut()) {
        // The original `default-run` target is replaced by the generated hot targets.
        v.remove("default-run");
      }
      let src_path = self.src_path.to_string_lossy();
      let lib = {
        let mut lib = Map::new();
        let name = files::lib::name(self);
        lib.insert(
          "crate-type".into(),
          toml::Value::Array(vec!["cdylib".into()]),
        );
        lib.insert("path".into(), src_path.to_string().into());
        lib.insert("name".into(), name.into());
        if build_rs_path.exists() {
          lib.insert(
            "build".into(),
            build_rs_path.to_string_lossy().to_string().into(),
          );
        }
        lib
      };
      let bin: toml::value::Array = vec![
        {
          let mut bin = Map::new();
          bin.insert("name".into(), files::hotbin::name(self).into());
          bin.insert("path".into(), src_path.to_string().into());
          bin.into()
        },
        {
          let mut bin = Map::new();
          bin.insert("name".into(), files::wrapper::name(self).into());
          bin.insert(
            "path".into(),
            files::wrapper::src_path(self)
              .to_string_lossy()
              .to_string()
              .into(),
          );

          if build_rs_path.exists() {
            bin.insert(
              "build".into(),
              build_rs_path.to_string_lossy().to_string().into(),
            );
          }
          bin.into()
        },
      ];

      t.insert("lib".into(), lib.into());
      t.insert("bin".into(), bin.into());
    };

    write_file(
      &self.hot_dir.join("Cargo.toml"),
      toml::to_string(&cargo)?.as_str(),
    )?;

    Ok(())
  }
  /// Scaffolds the entire hot project on disk: creates directories, the rewrite
  /// `Cargo.toml`, the wrapper source, build script, and persisted project data.
  pub fn init_hot_project(&self) -> Result<()> {
    std::fs::create_dir_all(files::lib::lib_clone_dir(self))?;
    std::fs::create_dir_all(files::workspace::cargo_config_dir(self))?;
    std::fs::create_dir_all(files::data_dir(self))?;
    std::fs::create_dir_all(&self.hot_dir)?;
    write_file(
      &files::workspace::cargo_config_file(self),
      format!(
        "[build]\ntarget-dir = \"{}\"",
        self.target_dir.to_string_lossy()
      )
      .as_str(),
    )?;

    write_file(
      &files::data::project_data_path(self),
      toml::to_string(&HotProjectStoreData {
        project: self.clone(),
        watch_src: HotLib::get_instance().watch_src.clone(),
      })
      .unwrap()
      .as_str(),
    )?;
    write_file(
      &files::wrapper::src_path(self),
      &format!(
        r#"fn main() {{ {}hotfnl::app({:?}); }}"#,
        &self.re_export,
        files::data::project_data_path(self)
      ),
    )?;

    self.write_cargo_toml()?;
    write_file(&files::data::log_path(self), "")?;

    if self.is_workspace {
      let workspace_lock = self.workspace_dir.join("Cargo.lock");
      std::fs::copy(
        &workspace_lock,
        self.hot_dir.parent().unwrap().join("Cargo.lock"),
      )?;
      self.write_cargo_workspace()?;
    } else {
      let root_lock = self.workspace_dir.join("Cargo.lock");
      std::fs::copy(
        &root_lock,
        self.hot_dir.parent().unwrap().join("Cargo.lock"),
      )?;
    };
    Ok(())
  }

  /// Builds a `Command` that runs the wrapper binary via `cargo run --bin
  /// <wrapper> -- <args>`.
  pub fn wrapper_command(&self, command_args: Option<Vec<String>>) -> Command {
    let mut command = Command::new("cargo");
    let arg = command_args.unwrap_or_else(|| args().skip(1).collect());
    command
      .args(["run", "--bin", files::wrapper::name(self).as_str(), "--"])
      .args(arg)
      .current_dir(&self.hot_dir);
    command
  }

  /// Builds a `Command` that runs the hot application binary directly.
  pub fn bin_target_command(&self) -> Command {
    let mut command = Command::new(files::hotbin::out_path(self));
    command.current_dir(files::profile_dir(self));
    command
  }

  /// Builds a `Command` that compiles the hot project with `cargo build`.
  pub fn rebuild_command(&self) -> Command {
    let mut command = Command::new("cargo");
    command
      .args(["build"])
      .args(&self.custom_args)
      .env(
        "HOT_PROJECT_DIR",
        self.root_dir.to_string_lossy().to_string(),
      )
      .current_dir(&self.hot_dir);
    command
  }

  pub fn write_state(&self, state: HotProjectState) -> Option<()> {
    std::fs::write(
      files::data::project_state_path(self),
      toml::to_string(&state).ok()?,
    )
    .ok()
  }

  /// Snapshots the built library into a versioned clone and updates the version file.
  ///
  /// Silently ignores I/O failures; used after a successful rebuild in the watch loop.
  pub fn clone_lib(&self) -> Option<u128> {
    let build_version = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .unwrap()
      .as_millis();

    std::fs::remove_dir_all(files::lib::lib_clone_dir(self)).ok()?;
    std::fs::create_dir_all(files::lib::lib_clone_dir(self)).ok()?;
    std::fs::rename(
      files::lib::out_path(self),
      files::lib::lib_version_path(self, build_version),
    )
    .ok()?;
    self.write_state(HotProjectState::BuildSuccess(build_version))?;
    Some(build_version)
  }
  pub fn read_state(state_path: &PathBuf) -> Option<HotProjectState> {
    let content = std::fs::read_to_string(state_path).ok()?;
    toml::from_str(&content).ok()
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HotProjectState {
  SourceChanged,
  Rebuilding,
  BuildSuccess(u128),
  BuildFailed,
}

/// Configuration for additional source paths to watch for changes.
///
/// Obtained via the `watch!` macro. Paths added here are watched by the rebuild loop so
/// that edits trigger a reload.
pub struct HotProjectWatcherConfig {}
impl HotProjectWatcherConfig {
  fn add_watch(&self, path: &str, recursive: bool) -> &Self {
    let path = clean_path(
      Path::new(&HotLib::get_instance().project.src_path.parent().unwrap())
        .join(path)
        .as_path(),
    );

    HotLib::get_instance_mut().watch_src.insert(path, recursive);
    self
  }
  /// Watches `path` (non-recursively) for changes.
  pub fn watch(&self, path: &str) -> &Self {
    self.add_watch(path, false)
  }

  /// Watches `path` recursively for changes.
  pub fn recursive(&self, path: &str) -> &Self {
    self.add_watch(path, true)
  }

  pub fn re_export(&self, str: &str) -> &Self {
    let mut str = str.to_string();
    if !str.ends_with("::") {
      str.push_str("::");
    }
    HotLib::get_instance_mut().project.re_export = str;
    self
  }
}
