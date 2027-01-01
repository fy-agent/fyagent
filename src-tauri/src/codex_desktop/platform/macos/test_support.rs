#![cfg(test)]
//! In-memory command/filesystem boundaries shared by the macOS unit tests.
//!
//! They intentionally model only the narrow adapter traits. No test here
//! reaches a host `hdiutil`, `ditto`, `open`, or Applications directory.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::{
    CommandInvocation, CommandOutput, CommandRunner, CommandRunnerError, MacosFileKind,
    MacosFilesystem, MacosFilesystemError, MacosFilesystemErrorKind,
};

#[derive(Clone)]
struct FakeEntry {
    kind: MacosFileKind,
    canonical: PathBuf,
    contents: Vec<u8>,
}

#[derive(Default)]
struct FakeFilesystemState {
    entries: BTreeMap<PathBuf, FakeEntry>,
    create_dir_failures: HashMap<PathBuf, MacosFilesystemErrorKind>,
}

/// An in-memory filesystem with component-aware directory moves. Tests
/// can configure only the errors relevant to their transaction branch.
#[derive(Clone, Default)]
pub struct FakeFilesystem {
    state: Arc<Mutex<FakeFilesystemState>>,
}

impl FakeFilesystem {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_dir(&self, path: impl AsRef<Path>) {
        let mut state = self.lock();
        insert_directory_and_ancestors(&mut state.entries, path.as_ref());
    }

    pub fn add_file(&self, path: impl AsRef<Path>) {
        self.add_file_with_contents(path, Vec::new());
    }

    pub fn add_file_with_contents(&self, path: impl AsRef<Path>, contents: impl Into<Vec<u8>>) {
        let path = path.as_ref().to_path_buf();
        let mut state = self.lock();
        if let Some(parent) = path.parent() {
            insert_directory_and_ancestors(&mut state.entries, parent);
        }
        state.entries.insert(
            path.clone(),
            FakeEntry {
                kind: MacosFileKind::File,
                canonical: path,
                contents: contents.into(),
            },
        );
    }

    pub fn add_symlink(&self, path: impl AsRef<Path>, canonical_target: impl AsRef<Path>) {
        let path = path.as_ref().to_path_buf();
        let mut state = self.lock();
        if let Some(parent) = path.parent() {
            insert_directory_and_ancestors(&mut state.entries, parent);
        }
        state.entries.insert(
            path,
            FakeEntry {
                kind: MacosFileKind::Symlink,
                canonical: canonical_target.as_ref().to_path_buf(),
                contents: Vec::new(),
            },
        );
    }

    pub fn contains(&self, path: impl AsRef<Path>) -> bool {
        self.lock().entries.contains_key(path.as_ref())
    }

    pub fn fail_create_dir_under(&self, path: impl AsRef<Path>, kind: MacosFilesystemErrorKind) {
        self.lock()
            .create_dir_failures
            .insert(path.as_ref().to_path_buf(), kind);
    }

    /// Model a successful `ditto` without involving the host filesystem.
    pub fn copy_tree(
        &self,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
    ) -> Result<(), MacosFilesystemError> {
        let source = source.as_ref();
        let destination = destination.as_ref();
        let mut state = self.lock();
        copy_tree(&mut state.entries, source, destination)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FakeFilesystemState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl MacosFilesystem for FakeFilesystem {
    fn directory_writable(&self, path: &Path) -> bool {
        !self
            .lock()
            .create_dir_failures
            .keys()
            .any(|root| path.starts_with(root))
    }
    fn read_dir(&self, path: &Path) -> Result<Vec<PathBuf>, MacosFilesystemError> {
        let state = self.lock();
        match state.entries.get(path) {
            Some(FakeEntry {
                kind: MacosFileKind::Directory,
                ..
            }) => {}
            Some(_) => return Err(filesystem_error(MacosFilesystemErrorKind::Invalid)),
            None => return Err(filesystem_error(MacosFilesystemErrorKind::NotFound)),
        }
        Ok(state
            .entries
            .keys()
            .filter(|candidate| candidate.parent() == Some(path))
            .cloned()
            .collect())
    }

    fn read_file_bounded(
        &self,
        path: &Path,
        max_bytes: u64,
    ) -> Result<Vec<u8>, MacosFilesystemError> {
        let state = self.lock();
        let entry = state
            .entries
            .get(path)
            .ok_or_else(|| filesystem_error(MacosFilesystemErrorKind::NotFound))?;
        if entry.kind != MacosFileKind::File || entry.contents.len() as u64 > max_bytes {
            return Err(filesystem_error(MacosFilesystemErrorKind::Invalid));
        }
        Ok(entry.contents.clone())
    }

    fn canonicalize(&self, path: &Path) -> Result<PathBuf, MacosFilesystemError> {
        self.lock()
            .entries
            .get(path)
            .map(|entry| entry.canonical.clone())
            .ok_or_else(|| filesystem_error(MacosFilesystemErrorKind::NotFound))
    }

    fn file_kind(&self, path: &Path) -> Result<MacosFileKind, MacosFilesystemError> {
        self.lock()
            .entries
            .get(path)
            .map(|entry| entry.kind)
            .ok_or_else(|| filesystem_error(MacosFilesystemErrorKind::NotFound))
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), MacosFilesystemError> {
        let mut state = self.lock();
        if let Some(kind) = state
            .create_dir_failures
            .iter()
            .find_map(|(root, kind)| path.starts_with(root).then_some(*kind))
        {
            return Err(filesystem_error(kind));
        }
        insert_directory_and_ancestors(&mut state.entries, path);
        Ok(())
    }

    fn rename(&self, source: &Path, destination: &Path) -> Result<(), MacosFilesystemError> {
        let mut state = self.lock();
        move_tree(&mut state.entries, source, destination)
    }

    fn remove_dir_all(&self, path: &Path) -> Result<(), MacosFilesystemError> {
        let mut state = self.lock();
        if state.entries.get(path).map(|entry| entry.kind) != Some(MacosFileKind::Directory) {
            return Err(filesystem_error(MacosFilesystemErrorKind::NotFound));
        }
        let paths = state
            .entries
            .keys()
            .filter(|candidate| candidate.starts_with(path))
            .cloned()
            .collect::<Vec<_>>();
        for path in paths {
            state.entries.remove(&path);
        }
        Ok(())
    }
}

fn insert_directory_and_ancestors(entries: &mut BTreeMap<PathBuf, FakeEntry>, path: &Path) {
    let mut ancestors = path.ancestors().collect::<Vec<_>>();
    ancestors.reverse();
    for ancestor in ancestors {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        entries
            .entry(ancestor.to_path_buf())
            .or_insert_with(|| FakeEntry {
                kind: MacosFileKind::Directory,
                canonical: ancestor.to_path_buf(),
                contents: Vec::new(),
            });
    }
}

fn copy_tree(
    entries: &mut BTreeMap<PathBuf, FakeEntry>,
    source: &Path,
    destination: &Path,
) -> Result<(), MacosFilesystemError> {
    if entries.get(source).map(|entry| entry.kind) != Some(MacosFileKind::Directory) {
        return Err(filesystem_error(MacosFilesystemErrorKind::NotFound));
    }
    if entries.contains_key(destination) {
        return Err(filesystem_error(MacosFilesystemErrorKind::AlreadyExists));
    }
    let copied = entries
        .iter()
        .filter(|(path, _)| path.starts_with(source))
        .map(|(path, entry)| (path.clone(), entry.clone()))
        .collect::<Vec<_>>();
    for (path, mut entry) in copied {
        let suffix = path
            .strip_prefix(source)
            .expect("copied source path remains below source root");
        let destination_path = destination.join(suffix);
        if entry.canonical.starts_with(source) {
            let canonical_suffix = entry
                .canonical
                .strip_prefix(source)
                .expect("canonical copied path remains below source root");
            entry.canonical = destination.join(canonical_suffix);
        }
        entries.insert(destination_path, entry);
    }
    Ok(())
}

fn move_tree(
    entries: &mut BTreeMap<PathBuf, FakeEntry>,
    source: &Path,
    destination: &Path,
) -> Result<(), MacosFilesystemError> {
    if entries.get(source).map(|entry| entry.kind) != Some(MacosFileKind::Directory) {
        return Err(filesystem_error(MacosFilesystemErrorKind::NotFound));
    }
    if entries.contains_key(destination) {
        return Err(filesystem_error(MacosFilesystemErrorKind::AlreadyExists));
    }
    let moved = entries
        .iter()
        .filter(|(path, _)| path.starts_with(source))
        .map(|(path, entry)| (path.clone(), entry.clone()))
        .collect::<Vec<_>>();
    for (path, _) in &moved {
        entries.remove(path);
    }
    for (path, mut entry) in moved {
        let suffix = path
            .strip_prefix(source)
            .expect("moved source path remains below source root");
        let destination_path = destination.join(suffix);
        if entry.canonical.starts_with(source) {
            let canonical_suffix = entry
                .canonical
                .strip_prefix(source)
                .expect("canonical moved path remains below source root");
            entry.canonical = destination.join(canonical_suffix);
        }
        entries.insert(destination_path, entry);
    }
    Ok(())
}

fn filesystem_error(kind: MacosFilesystemErrorKind) -> MacosFilesystemError {
    MacosFilesystemError { kind }
}

#[derive(Clone)]
struct QueuedCommand {
    program: &'static str,
    result: CommandOutput,
}

type CommandHook = Arc<dyn Fn(&CommandInvocation) + Send + Sync>;

/// Queue-based fake runner. It asserts the exact command order while
/// keeping command arguments available for security assertions.
#[derive(Default)]
pub struct FakeRunner {
    queued: Mutex<VecDeque<QueuedCommand>>,
    invocations: Mutex<Vec<CommandInvocation>>,
    hook: Mutex<Option<CommandHook>>,
}

impl FakeRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn queue_success(&self, program: &'static str, stdout: impl Into<Vec<u8>>) {
        self.queue(program, CommandOutput::success(stdout));
    }

    pub fn queue_failure(
        &self,
        program: &'static str,
        status_code: Option<i32>,
        stderr: impl Into<Vec<u8>>,
    ) {
        self.queue(program, CommandOutput::failure(status_code, stderr));
    }

    pub fn set_hook(&self, hook: CommandHook) {
        *self
            .hook
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hook);
    }

    pub fn invocations(&self) -> Vec<CommandInvocation> {
        self.invocations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn assert_drained(&self) {
        let queued = self
            .queued
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(queued.is_empty(), "unused fake command responses remain");
    }

    fn queue(&self, program: &'static str, result: CommandOutput) {
        self.queued
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back(QueuedCommand { program, result });
    }
}

impl CommandRunner for FakeRunner {
    fn run(&self, invocation: &CommandInvocation) -> Result<CommandOutput, CommandRunnerError> {
        let queued = self
            .queued
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front()
            .expect("unexpected macOS command invocation");
        assert_eq!(queued.program, invocation.program());
        self.invocations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(invocation.clone());
        if let Some(hook) = self
            .hook
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            hook(invocation);
        }
        Ok(queued.result)
    }
}
