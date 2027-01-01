#![cfg(test)]
use std::collections::{HashMap, HashSet};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Event {
    Open {
        path: String,
        rights: RegistryRights,
    },
    Create {
        path: String,
        rights: RegistryRights,
    },
    Inspect(String),
}

struct FakeBackend {
    events: Vec<Event>,
    symbolic_paths: HashSet<String>,
    create_disposition: CreateDisposition,
    open_errors: HashMap<String, &'static str>,
    create_errors: HashMap<String, &'static str>,
    inspect_errors: HashMap<String, &'static str>,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self {
            events: Vec::new(),
            symbolic_paths: HashSet::new(),
            create_disposition: CreateDisposition::CreatedNew,
            open_errors: HashMap::new(),
            create_errors: HashMap::new(),
            inspect_errors: HashMap::new(),
        }
    }
}

impl RegistryBackend for FakeBackend {
    type Handle = String;
    type Error = &'static str;

    fn root(&self) -> Self::Handle {
        "HKEY_USERS".to_owned()
    }

    fn open_link(
        &mut self,
        parent: &Self::Handle,
        component: &str,
        rights: RegistryRights,
    ) -> Result<Self::Handle, Self::Error> {
        let path = format!(r"{parent}\{component}");
        self.events.push(Event::Open {
            path: path.clone(),
            rights,
        });
        if let Some(error) = self.open_errors.get(&path) {
            return Err(*error);
        }
        Ok(path)
    }

    fn create_or_open(
        &mut self,
        parent: &Self::Handle,
        component: &str,
        rights: RegistryRights,
    ) -> Result<(Self::Handle, CreateDisposition), Self::Error> {
        let path = format!(r"{parent}\{component}");
        self.events.push(Event::Create {
            path: path.clone(),
            rights,
        });
        if let Some(error) = self.create_errors.get(&path) {
            return Err(*error);
        }
        Ok((path, self.create_disposition))
    }

    fn has_symbolic_link_value(&mut self, handle: &Self::Handle) -> Result<bool, Self::Error> {
        self.events.push(Event::Inspect(handle.clone()));
        if let Some(error) = self.inspect_errors.get(handle) {
            return Err(*error);
        }
        Ok(self.symbolic_paths.contains(handle))
    }
}

const SID: &str = "S-1-5-21-100-200-300-1001";

#[test]
fn open_only_traverses_every_fixed_run_component_with_open_link() {
    let mut backend = FakeBackend::default();
    let handle = open_known_location(
        &mut backend,
        SID,
        ShellUserRegistryLocation::Run,
        RegistryRights::UPDATE_VALUES,
        false,
    )
    .expect("fixed Run path should open");

    assert_eq!(
        handle,
        format!(r"HKEY_USERS\{SID}\Software\Microsoft\Windows\CurrentVersion\Run")
    );
    let opened: Vec<_> = backend
        .events
        .iter()
        .filter_map(|event| match event {
            Event::Open { path, .. } => Some(path.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(opened.len(), 6);
    assert!(opened.iter().all(|path| handle.starts_with(path)));
    assert_eq!(
        backend
            .events
            .iter()
            .filter(|event| matches!(event, Event::Inspect(_)))
            .count(),
        6
    );
}

#[test]
fn inventory_locations_are_fixed_component_chains_not_caller_paths() {
    for (location, expected) in [
        (
            ShellUserRegistryLocation::Uninstall,
            format!(r"HKEY_USERS\{SID}\Software\Microsoft\Windows\CurrentVersion\Uninstall"),
        ),
        (
            ShellUserRegistryLocation::AppPaths,
            format!(r"HKEY_USERS\{SID}\Software\Microsoft\Windows\CurrentVersion\App Paths"),
        ),
    ] {
        let mut backend = FakeBackend::default();
        let handle = open_known_location(
            &mut backend,
            SID,
            location,
            RegistryRights::INVENTORY_PARENT_READ,
            false,
        )
        .expect("fixed inventory parent should open");
        assert_eq!(handle, expected);
        let opens: Vec<_> = backend
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Open { path, rights } => Some((path, rights)),
                Event::Inspect(_) => None,
                Event::Create { .. } => panic!("inventory traversal must stay read-only"),
            })
            .collect();
        let (leaf_path, leaf_rights) = opens.last().expect("inventory leaf must open");
        assert_eq!(leaf_path.as_str(), expected);
        assert_eq!(**leaf_rights, RegistryRights::INVENTORY_PARENT_READ);
        assert!(leaf_rights.query_value);
        assert!(leaf_rights.enumerate_subkeys);
        assert!(!leaf_rights.create_subkey);
        assert!(!leaf_rights.set_value);
        assert!(opens[..opens.len() - 1]
            .iter()
            .all(|(_, rights)| **rights == RegistryRights::TRAVERSE));
    }

    assert_eq!(
        MachineRegistryLocation::Uninstall.components(),
        [
            "Software",
            "Microsoft",
            "Windows",
            "CurrentVersion",
            "Uninstall",
        ]
    );
    assert_eq!(
        MachineRegistryLocation::AppPaths.components(),
        [
            "Software",
            "Microsoft",
            "Windows",
            "CurrentVersion",
            "App Paths",
        ]
    );
}

#[test]
fn any_leaf_or_intermediate_symbolic_link_marker_rejects_the_traversal() {
    let cases = [
        (
            ShellUserRegistryLocation::Environment,
            format!(r"HKEY_USERS\{SID}\Environment"),
        ),
        (
            ShellUserRegistryLocation::Run,
            format!(r"HKEY_USERS\{SID}\Software\Microsoft"),
        ),
    ];

    for (location, symbolic_path) in cases {
        let mut backend = FakeBackend::default();
        backend.symbolic_paths.insert(symbolic_path);

        let result = open_known_location(
            &mut backend,
            SID,
            location,
            RegistryRights::READ_VALUES,
            false,
        );

        assert_eq!(result, Err(RegistryTraversalError::SymbolicLinkComponent));
    }
}

#[test]
fn newly_created_leaf_uses_only_the_returned_pinned_handle() {
    let mut backend = FakeBackend::default();
    let handle = open_known_location(
        &mut backend,
        SID,
        ShellUserRegistryLocation::Environment,
        RegistryRights::UPDATE_VALUES,
        true,
    )
    .expect("new Environment leaf should be usable");

    assert_eq!(handle, format!(r"HKEY_USERS\{SID}\Environment"));
    assert_eq!(
        backend
            .events
            .iter()
            .filter(|event| matches!(event, Event::Create { .. }))
            .count(),
        1
    );
    assert_eq!(
        backend
            .events
            .iter()
            .filter(
                |event| matches!(event, Event::Open { path, .. } if path.ends_with("Environment"))
            )
            .count(),
        0
    );
}

#[test]
fn existing_create_result_is_discarded_and_reopened_as_a_link() {
    let mut backend = FakeBackend {
        create_disposition: CreateDisposition::OpenedExisting,
        ..FakeBackend::default()
    };
    open_known_location(
        &mut backend,
        SID,
        ShellUserRegistryLocation::Environment,
        RegistryRights::UPDATE_VALUES,
        true,
    )
    .expect("normal existing Environment leaf should reopen");

    let environment_path = format!(r"HKEY_USERS\{SID}\Environment");
    let leaf_events: Vec<_> = backend
        .events
        .iter()
        .filter(|event| match event {
            Event::Create { path, .. } | Event::Open { path, .. } => path == &environment_path,
            Event::Inspect(_) => false,
        })
        .collect();
    assert!(matches!(leaf_events[0], Event::Create { .. }));
    assert!(matches!(leaf_events[1], Event::Open { .. }));
}

#[test]
fn existing_create_result_cannot_hide_a_symbolic_link_leaf() {
    let environment_path = format!(r"HKEY_USERS\{SID}\Environment");
    let mut backend = FakeBackend {
        symbolic_paths: HashSet::from([environment_path]),
        create_disposition: CreateDisposition::OpenedExisting,
        ..FakeBackend::default()
    };

    let result = open_known_location(
        &mut backend,
        SID,
        ShellUserRegistryLocation::Environment,
        RegistryRights::UPDATE_VALUES,
        true,
    );

    assert_eq!(result, Err(RegistryTraversalError::SymbolicLinkComponent));
}

#[test]
fn rights_are_minimal_and_create_permission_stays_on_the_parent() {
    let mut backend = FakeBackend::default();
    open_known_location(
        &mut backend,
        SID,
        ShellUserRegistryLocation::Environment,
        RegistryRights::UPDATE_VALUES,
        true,
    )
    .expect("Environment leaf should create");

    assert!(matches!(
        &backend.events[0],
        Event::Open { rights, .. }
            if *rights == RegistryRights::TRAVERSE.with_create_subkey()
    ));
    assert!(matches!(
        &backend.events[2],
        Event::Create { rights, .. } if *rights == RegistryRights::UPDATE_VALUES
    ));
}

#[test]
fn missing_fixed_component_propagates_the_backend_error_and_stops_traversal() {
    let missing_path = format!(r"HKEY_USERS\{SID}\Software\Microsoft");
    let mut backend = FakeBackend::default();
    backend
        .open_errors
        .insert(missing_path.clone(), "missing component");

    let result = open_known_location(
        &mut backend,
        SID,
        ShellUserRegistryLocation::Run,
        RegistryRights::READ_VALUES,
        false,
    );

    assert_eq!(
        result,
        Err(RegistryTraversalError::Backend("missing component"))
    );
    assert!(matches!(
        backend.events.last(),
        Some(Event::Open { path, .. }) if path == &missing_path
    ));
    assert!(!backend.events.iter().any(|event| {
        matches!(event, Event::Open { path, .. } if path.ends_with(r"Microsoft\Windows"))
    }));
}

#[test]
fn create_and_inspection_backend_errors_are_not_collapsed_into_security_errors() {
    let environment_path = format!(r"HKEY_USERS\{SID}\Environment");

    let mut create_failure = FakeBackend::default();
    create_failure
        .create_errors
        .insert(environment_path.clone(), "create failed");
    assert_eq!(
        open_known_location(
            &mut create_failure,
            SID,
            ShellUserRegistryLocation::Environment,
            RegistryRights::UPDATE_VALUES,
            true,
        ),
        Err(RegistryTraversalError::Backend("create failed"))
    );

    let mut inspection_failure = FakeBackend::default();
    inspection_failure
        .inspect_errors
        .insert(environment_path, "inspection failed");
    assert_eq!(
        open_known_location(
            &mut inspection_failure,
            SID,
            ShellUserRegistryLocation::Environment,
            RegistryRights::READ_VALUES,
            false,
        ),
        Err(RegistryTraversalError::Backend("inspection failed"))
    );
}
