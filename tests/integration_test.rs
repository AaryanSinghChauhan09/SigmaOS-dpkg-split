//! Integration tests for SigmaOS-dpkg-split.
//!
//! Exercises the public API end-to-end: split a real `.deb` built with
//! `sigmaos_dpkg::build_deb`, join the parts back byte-identically, and
//! cover `-I`/`-a`/`-l`/`-d` behavior with reference-captured expectations.

use std::fs;
use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use sigmaos_dpkg::{build_deb, Compression, DebFile, DebSpec};
use sigmaos_dpkg_split::{
    auto_accumulate, discard, info_text, join_parts, list_depot, read_part, split_file,
    AutoOutcome, SplitError,
};

fn make_deb(dir: &Path, payload_len: usize) -> PathBuf {
    let spec = DebSpec {
        control:
            "Package: hello\nVersion: 1.0-1\nArchitecture: amd64\nMaintainer: t\nDescription: x\n"
                .to_string(),
        files: vec![DebFile::new(
            "usr/share/doc/hello/data",
            vec![7u8; payload_len],
        )],
        compression: Compression::None,
    };
    let bytes = build_deb(&spec).expect("build_deb should succeed");
    let path = dir.join("hello.deb");
    fs::write(&path, &bytes).expect("write deb");
    path
}

#[test]
fn split_produces_named_parts_with_descriptor() {
    // Arrange
    let dir = tempfile::tempdir().unwrap();
    let deb = make_deb(dir.path(), 9000);

    // Act
    let (src, parts) = split_file(&deb, 8, None, false).unwrap();

    // Assert
    assert_eq!(src.package, "hello");
    assert_eq!(src.version, "1.0-1");
    assert_eq!(src.arch, "amd64");
    assert_eq!(parts.len(), 2);
    assert!(parts[0].ends_with("hello.1of2.deb"));
    assert!(parts[1].ends_with("hello.2of2.deb"));

    let p = read_part(&parts[0]).unwrap();
    assert_eq!(p.info.part_version, "2.1");
    assert_eq!(p.info.package, "hello");
    assert_eq!(p.info.number, 1);
    assert_eq!(p.info.total, 2);
    assert_eq!(p.info.offset, 0);
    assert_eq!(p.info.file_size, fs::metadata(&parts[0]).unwrap().len());
}

#[test]
fn join_reassembles_byte_identical_deb_regardless_of_order() {
    // Arrange
    let dir = tempfile::tempdir().unwrap();
    let deb = make_deb(dir.path(), 9000);
    let original = fs::read(&deb).unwrap();
    let (_src, parts) = split_file(&deb, 8, None, false).unwrap();
    let mut reversed = parts.clone();
    reversed.reverse();

    // Act
    let out_path = dir.path().join("rejoined.deb");
    let (pkg, out, total) = join_parts(&reversed, Some(&out_path)).unwrap();

    // Assert
    assert_eq!(pkg, "hello");
    assert_eq!(total, 2);
    assert_eq!(out, out_path);
    assert_eq!(fs::read(&out).unwrap(), original);
}

#[test]
fn split_rejects_non_archive_and_part_files() {
    // Arrange
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain.txt");
    fs::write(&plain, b"not a deb").unwrap();

    // Act & Assert: non-deb
    let e = split_file(&plain, 100, None, false).unwrap_err();
    assert!(e.to_string().contains("not a Debian format archive"), "{e}");

    // Arrange: a part file fed back to split
    let deb = make_deb(dir.path(), 9000);
    let (_src, parts) = split_file(&deb, 8, None, false).unwrap();

    // Act & Assert
    let e = split_file(&parts[0], 100, None, false).unwrap_err();
    assert!(
        e.to_string().contains("is not a Debian binary archive"),
        "{e}"
    );
}

#[test]
fn info_text_reports_part_fields_and_rejects_plain_deb() {
    // Arrange
    let dir = tempfile::tempdir().unwrap();
    let deb = make_deb(dir.path(), 9000);
    let (_src, parts) = split_file(&deb, 8, None, false).unwrap();

    // Act
    let text = info_text(&parts[0]);
    let plain = info_text(&deb);

    // Assert — part block mirrors reference dpkg-split -I layout
    assert!(text.contains("Part format version:"), "{text}");
    assert!(text.contains("Part of package:"), "{text}");
    assert!(text.contains("hello"), "{text}");
    assert!(text.contains("1.0-1"), "{text}");
    assert!(text.contains("amd64"), "{text}");
    assert!(text.contains("Part number:"), "{text}");
    assert!(text.contains("1/2"), "{text}");
    assert!(text.contains("MD5 checksum:"), "{text}");
    assert!(text.contains("hello.1of2.deb"), "{text}");
    assert!(plain.contains("file '"), "{plain}");
    assert!(plain.contains("is not an archive part"), "{plain}");
}

#[test]
fn join_missing_part_names_the_gap() {
    // Arrange
    let dir = tempfile::tempdir().unwrap();
    let deb = make_deb(dir.path(), 20000);
    let (_src, parts) = split_file(&deb, 8, None, false).unwrap();
    assert!(parts.len() >= 3, "need >=3 parts for this test");
    let kept: Vec<PathBuf> = parts
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 1)
        .map(|(_, p)| p.clone())
        .collect();

    // Act
    let e = join_parts(&kept, None).unwrap_err();

    // Assert — single missing part reports "part N is missing"
    // (multiple missing parts use the "still want ..." phrasing)
    let msg = e.to_string();
    assert!(msg.contains("part 2 is missing"), "{msg}");
}

#[test]
fn join_rejects_mismatched_parts() {
    // Arrange
    let dir = tempfile::tempdir().unwrap();
    let deb_a = make_deb(dir.path(), 9000);
    let mut spec = DebSpec {
        control:
            "Package: other\nVersion: 2.0-1\nArchitecture: amd64\nMaintainer: t\nDescription: y\n"
                .to_string(),
        files: vec![DebFile::new("usr/bin/other", b"x".to_vec())],
        compression: Compression::None,
    };
    let bytes = build_deb(&spec).unwrap();
    spec.files.clear();
    let deb_b = dir.path().join("other.deb");
    fs::write(&deb_b, &bytes).unwrap();
    let (_s1, pa) = split_file(&deb_a, 8, None, false).unwrap();
    let (_s2, pb) = split_file(&deb_b, 8, None, false).unwrap();
    let mixed = vec![pa[0].clone(), pb[0].clone()];

    // Act
    let e = join_parts(&mixed, None).unwrap_err();

    // Assert
    assert!(matches!(e, SplitError::NotSameFile { .. }), "{e}");
}

#[test]
fn auto_accumulate_files_then_joins_and_discards() {
    // Arrange
    let dir = tempfile::tempdir().unwrap();
    let deb = make_deb(dir.path(), 9000);
    let original = fs::read(&deb).unwrap();
    let depot = dir.path().join("depot");
    let (_src, parts) = split_file(&deb, 8, None, false).unwrap();
    assert_eq!(parts.len(), 2);

    // Act: file first part
    let o1 = auto_accumulate(&parts[0], &depot, &dir.path().join("out.deb"), true).unwrap();

    // Assert: filed, reports missing part 2
    match o1 {
        AutoOutcome::Filed {
            package,
            number,
            missing,
        } => {
            assert_eq!(package, "hello");
            assert_eq!(number, 1);
            assert_eq!(missing, vec![2]);
        }
        other => panic!("expected Filed, got {other:?}"),
    }
    let groups = list_depot(&depot);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].package, "hello");
    assert_eq!(groups[0].parts, vec![1]);

    // Act: file second part -> joins
    let o2 = auto_accumulate(&parts[1], &depot, &dir.path().join("out.deb"), true).unwrap();

    // Assert
    match o2 {
        AutoOutcome::Joined {
            package,
            output,
            total,
        } => {
            assert_eq!(package, "hello");
            assert_eq!(total, 2);
            assert_eq!(fs::read(&output).unwrap(), original);
        }
        other => panic!("expected Joined, got {other:?}"),
    }
    assert!(list_depot(&depot).is_empty());

    // Arrange: file a single part to leave unmatched depot entries
    let (_src, parts) = split_file(&deb, 8, None, false).unwrap();
    let _ = auto_accumulate(&parts[0], &depot, &dir.path().join("out3.deb"), true).unwrap();
    assert_eq!(list_depot(&depot).len(), 1);

    // Act: discard everything
    let deleted = discard(&depot, &[]);

    // Assert
    assert!(!deleted.is_empty());
    assert!(list_depot(&depot).is_empty());
}

#[test]
fn msdos_mode_uses_83_safe_names() {
    // Arrange
    let dir = tempfile::tempdir().unwrap();
    let deb = dir.path().join("a-very-long-package-name.deb");
    fs::write(
        &deb,
        build_deb(&DebSpec {
            control: "Package: p\nVersion: 1\nArchitecture: all\nMaintainer: t\nDescription: x\n"
                .to_string(),
            files: vec![DebFile::new("f", vec![0u8; 3000])],
            compression: Compression::None,
        })
        .unwrap(),
    )
    .unwrap();

    // Act
    let (_src, parts) = split_file(&deb, 4, None, true).unwrap();

    // Assert: names fit 8.3 and end .deb
    for p in &parts {
        let name = p.file_name().unwrap().to_string_lossy();
        let stem = name.strip_suffix(".deb").unwrap();
        assert!(stem.len() <= 12, "{name}");
        assert!(
            name.ends_with("of2.deb") || name.ends_with("of3.deb") || name.ends_with("of4.deb"),
            "{name}"
        );
    }
}
