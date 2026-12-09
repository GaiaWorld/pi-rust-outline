//! 验证目录角色和清单错误均可经公开接口（public API）取得。

#![cfg(feature = "cargo")]

use pi_result::ErrorKind;
use pi_rust_outline::cargo::{classify_cargo_directory, CargoDirectoryKind};

/// 按本目录清单识别软件包（package）、工作区（workspace）及兼具两种角色的目录。
#[test]
fn test_cargo_directory_roles_follow_manifest_tables() {
    assert_eq!(
        classify_cargo_directory(None).unwrap(),
        CargoDirectoryKind::NoManifest
    );
    for (text, role) in [
        (
            "[package]\nname = 'net'\nworkspace = '../..'",
            CargoDirectoryKind::Package,
        ),
        (
            "\u{feff}[workspace]\r\nmembers = ['crates/*']\r\n",
            CargoDirectoryKind::Workspace,
        ),
        (
            "[workspace]\n[package]\nname = 'root'",
            CargoDirectoryKind::PackageAndWorkspace,
        ),
        ("[project]\nname = 'old'", CargoDirectoryKind::Package),
        (
            "[project]\nname = 'old'\n[workspace]\n[package]\nname = 'root'",
            CargoDirectoryKind::PackageAndWorkspace,
        ),
        (
            "package.name = 'dotted'\n[workspace.metadata]\nname = 'tool'",
            CargoDirectoryKind::PackageAndWorkspace,
        ),
        (
            "# [workspace]\n[package]\nname = '[workspace]'",
            CargoDirectoryKind::Package,
        ),
    ] {
        assert_eq!(
            classify_cargo_directory(Some(text.as_bytes())).unwrap(),
            role,
            "{text}"
        );
    }
}

/// 不完整的语法、无效的 UTF-8 及错误的声明值从公开入口返回诊断（diagnostic）。
#[test]
fn test_cargo_directory_rejects_invalid_inputs() {
    for text in [
        b"\xff".as_slice(),
        b"[package",
        b"workspace = 1\n[package]\nname = 'root'",
        b"package = false\n[project]\nname = 'old'",
        b"project = false\n[package]\nname = 'root'",
        b"version = '0.1.0'",
        b"[[workspace]]",
        b"",
    ] {
        let error = classify_cargo_directory(Some(text)).unwrap_err();
        assert_eq!(
            error.current_context(),
            &ErrorKind::InvalidInput,
            "{text:?}"
        );
    }
    let error = classify_cargo_directory(Some(b"[package]\nname = '\xff'")).unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<std::str::Utf8Error>()
            .unwrap()
            .valid_up_to(),
        18
    );
}
