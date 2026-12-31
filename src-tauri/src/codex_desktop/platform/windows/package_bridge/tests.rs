#![cfg(test)]
use super::*;
use windows::Win32::Storage::FileSystem::{
    FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, FILE_WRITE_EA, WRITE_DAC, WRITE_OWNER,
};

#[test]
fn directory_identity_ignores_index_size_and_links_but_files_do_not() {
    let captured = NativeFileIdentity {
        volume_serial: 7,
        file_index: 11,
        size: 4096,
        number_of_links: 1,
    };
    let grown = NativeFileIdentity {
        size: 8192,
        number_of_links: 2,
        ..captured
    };
    assert!(captured.same_object(&grown, NativeObjectKind::Directory));
    assert!(!captured.same_object(&grown, NativeObjectKind::RegularFile));
    assert!(captured.same_object(&captured, NativeObjectKind::RegularFile));

    let replaced = NativeFileIdentity {
        file_index: 12,
        ..captured
    };
    let other_volume = NativeFileIdentity {
        volume_serial: 8,
        ..captured
    };
    for kind in [NativeObjectKind::Directory, NativeObjectKind::RegularFile] {
        assert!(!captured.same_object(&replaced, kind));
        assert!(!captured.same_object(&other_volume, kind));
    }
}

#[test]
fn held_directory_survives_index_growth_but_not_replacement() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    std::fs::create_dir(&parent).unwrap();
    let held = HeldObject::capture(
        open_absolute_directory_no_follow(&parent).unwrap(),
        NativeObjectKind::Directory,
    )
    .unwrap();
    let before = held.identity;
    for index in 0..400 {
        std::fs::create_dir(parent.join(format!("sibling-entry-with-a-long-name-{index:04}")))
            .unwrap();
    }
    let after = native_file_identity(&held.file, NativeObjectKind::Directory).unwrap();
    // Keep the regression meaningful: the directory index really grew.
    assert_ne!(before.size, after.size);
    held.recheck()
        .expect("sibling entries must not rebind a held directory");

    let replacement_root = root.path().join("replacement");
    std::fs::create_dir(&replacement_root).unwrap();
    let replacement = native_file_identity(
        &open_absolute_directory_no_follow(&replacement_root).unwrap(),
        NativeObjectKind::Directory,
    )
    .unwrap();
    assert!(!before.same_object(&replacement, NativeObjectKind::Directory));

    let changed = HeldObject {
        file: open_absolute_directory_no_follow(&replacement_root).unwrap(),
        identity: before,
        kind: NativeObjectKind::Directory,
    };
    changed
        .recheck()
        .expect("a directory file index is not an install failure");
}

#[test]
fn rename_buffer_includes_the_complete_inline_structure() {
    let name_bytes = INSTALLER_FILE_NAME.encode_utf16().count() * size_of::<u16>();
    let buffer_size = rename_information_buffer_size(name_bytes).unwrap();

    assert_eq!(
        buffer_size,
        size_of::<FILE_RENAME_INFORMATION>() + name_bytes
    );
    assert!(buffer_size > offset_of!(FILE_RENAME_INFORMATION, FileName) + name_bytes);
}

#[test]
fn fixed_layout_names_are_single_safe_components() {
    for name in [
        PACKAGE_BRIDGE_ROOT_DIRECTORY,
        PACKAGE_BRIDGE_VERSION_DIRECTORY,
        PACKAGE_BRIDGE_PART_FILE_NAME,
        INSTALLER_FILE_NAME,
    ] {
        let components = Path::new(name).components().collect::<Vec<_>>();
        assert_eq!(components.len(), 1);
        assert!(matches!(components[0], Component::Normal(_)));
    }
    assert_ne!(PACKAGE_BRIDGE_PART_FILE_NAME, INSTALLER_FILE_NAME);
}

#[test]
fn sha256_decoder_accepts_only_canonical_lowercase_hex() {
    let value = "0123456789abcdef".repeat(4);
    let decoded = decode_sha256(&value).expect("canonical checksum");
    assert_eq!(
        &decoded[..8],
        &[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]
    );
    assert!(decode_sha256(&value.to_ascii_uppercase()).is_none());
    assert!(decode_sha256(&value[..63]).is_none());
    assert!(decode_sha256(&format!("{}g", &value[..63])).is_none());
}

#[test]
fn orphan_cleanup_admits_only_canonical_operation_components() {
    let canonical = "0123456789abcdef".repeat(4);
    assert!(is_canonical_operation_directory_name(OsStr::new(
        &canonical
    )));
    assert!(!is_canonical_operation_directory_name(OsStr::new(
        &canonical.to_ascii_uppercase()
    )));
    assert!(!is_canonical_operation_directory_name(OsStr::new(
        &canonical[..63]
    )));
    assert!(!is_canonical_operation_directory_name(OsStr::new(
        &format!("{}g", &canonical[..63])
    )));
    assert!(!is_canonical_operation_directory_name(OsStr::new(
        "../0123456789abcdef"
    )));
    assert!(!is_canonical_operation_directory_name(OsStr::new(
        &"0".repeat(BRIDGE_OPERATION_ID_BYTES * 2)
    )));
}

#[test]
fn stable_traverse_ace_cannot_list_create_write_or_delete() {
    let mask = DIRECTORY_TRAVERSE_ONLY_MASK;
    assert_ne!(mask & FILE_TRAVERSE.0, 0);
    assert_eq!(
        mask & windows::Win32::Storage::FileSystem::FILE_LIST_DIRECTORY.0,
        0
    );
    assert_eq!(
        mask & windows::Win32::Storage::FileSystem::FILE_ADD_FILE.0,
        0
    );
    assert_eq!(
        mask & windows::Win32::Storage::FileSystem::FILE_ADD_SUBDIRECTORY.0,
        0
    );
    assert_eq!(mask & FILE_DELETE_CHILD.0, 0);
    assert_eq!(mask & DELETE.0, 0);
    assert_eq!(mask & WRITE_DAC.0, 0);
    assert_eq!(mask & WRITE_OWNER.0, 0);
}

#[test]
fn every_exact_descriptor_is_allow_only_and_has_three_aces() {
    for kind in [
        DescriptorKind::StableDirectory,
        DescriptorKind::OperationDirectory,
        DescriptorKind::PackageLeaf,
        DescriptorKind::ExecutableLeaf,
    ] {
        let aces = kind.expected_aces();
        assert_eq!(aces.len(), 3);
        assert_eq!(aces[0].principal, ExpectedPrincipal::Administrators);
        assert_eq!(aces[0].mask, ADMINISTRATORS_FULL_MASK);
    }

    let forbidden_mutation = windows::Win32::Storage::FileSystem::FILE_WRITE_DATA.0
        | windows::Win32::Storage::FileSystem::FILE_APPEND_DATA.0
        | FILE_WRITE_EA.0
        | FILE_WRITE_ATTRIBUTES.0
        | FILE_DELETE_CHILD.0
        | DELETE.0
        | WRITE_DAC.0
        | WRITE_OWNER.0;
    assert_eq!(OPERATION_DIRECTORY_ACES[2].mask & forbidden_mutation, 0);
    assert_eq!(PACKAGE_LEAF_ACES[2].mask & forbidden_mutation, 0);
    assert_eq!(EXECUTABLE_LEAF_ACES[2].mask & forbidden_mutation, 0);
    assert_ne!(
        EXECUTABLE_LEAF_ACES[2].mask & windows::Win32::Storage::FileSystem::FILE_EXECUTE.0,
        0
    );
}
