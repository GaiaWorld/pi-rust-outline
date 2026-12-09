use pi_result::{ErrorKind, Report, Stage};
use toml::de::{DeTable, DeValue};

// 声明识别与错误位置由 tests/cargo.rs 的两个公开入口用例验证。
fn classify_cargo_directory_inner(
    manifest: Option<&[u8]>,
) -> pi_result::Result<CargoDirectoryKind> {
    let Some(manifest) = manifest else {
        return Ok(CargoDirectoryKind::NoManifest);
    };
    let text = std::str::from_utf8(manifest).map_err(|error| {
        Report::new(error)
            .attach(Stage("cargo_manifest_utf8"))
            .change_context(ErrorKind::InvalidInput)
    })?;
    let table = DeTable::parse(text).map_err(|error| {
        Report::new(error)
            .attach(Stage("cargo_manifest_toml"))
            .change_context(ErrorKind::InvalidInput)
    })?;
    let document = DeValue::Table(table.into_inner());
    let package = document.get("package");
    let project = document.get("project");
    let workspace = document.get("workspace");
    // Cargo 先检查各声明的类型，再决定软件包（package）的优先级。
    for (name, value) in [
        ("package", package),
        ("project", project),
        ("workspace", workspace),
    ] {
        let Some(value) = value else { continue };
        if value.get_ref().as_table().is_none() {
            let span = value.span();
            return Err(Report::new(ErrorKind::InvalidInput)
                .attach(Stage("cargo_manifest_role"))
                .attach(format!(
                    "Cargo 清单的 {name} 在字节 {}..{} 须声明为表",
                    span.start, span.end
                ))
                .attach_opaque(span));
        }
    }

    match (package.or(project).is_some(), workspace.is_some()) {
        (true, true) => Ok(CargoDirectoryKind::PackageAndWorkspace),
        (true, false) => Ok(CargoDirectoryKind::Package),
        (false, true) => Ok(CargoDirectoryKind::Workspace),
        (false, false) => Err(Report::new(ErrorKind::InvalidInput)
            .attach(Stage("cargo_manifest_role"))
            .attach("Cargo 清单缺少 package、project 或 workspace 声明")),
    }
}
