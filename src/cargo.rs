//! 从 Cargo 清单（Cargo manifest）判断当前目录声明的角色。

// @trace 1
/// Cargo 清单（Cargo manifest）为当前目录声明的角色。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CargoDirectoryKind {
    /// 宿主（host）确认本目录没有 Cargo 清单。
    NoManifest,
    /// 本目录声明软件包（package）。
    Package,
    /// 本目录声明工作区（workspace），使用虚拟清单（virtual manifest）。
    Workspace,
    /// 本目录同时声明工作区和根软件包（root package）。
    PackageAndWorkspace,
}

// 从宿主交来的清单字节核对 UTF-8 和 TOML。根据顶层工作区表及软件包表识别目录角色。
// package 优先，缺席时读取 Cargo 兼容的旧式 project 表。清单位置及解析错误经 pi_result 返回。

// @trace 2
/// 读取该目录 `Cargo.toml` 声明的角色。宿主确认文件缺失时传入 `None`。
///
/// 错误包含清单编码、TOML 语法及不合法或缺少顶层角色声明。有可定位的错误时保留字节位置。
/// 结果描述当前清单的声明。实际工作区成员及编译目标由宿主读取 Cargo 元数据（metadata）。
pub fn classify_cargo_directory(manifest: Option<&[u8]>) -> pi_result::Result<CargoDirectoryKind> {
    classify_cargo_directory_inner(manifest)
}

include!("cargo_inner.rs");
