impl<C: Codec> Serializer<C> {
    fn capture_module_snapshot_inner(
        &self,
        _scope: ModuleScope,
        _input: DiffInput<&FileInventory>,
    ) -> pi_result::Result<Archive> {
        todo!("按清单中的虚拟路径构造范围根、目录和 Rust 文件记录，核对预算后发布模块树快照")
    }

    fn capture_module_update_inner(
        &self,
        _before: &Archive,
        _after: &Archive,
        _files_with_changed_mtime: &[u64],
    ) -> pi_result::Result<SnapshotUpdate> {
        todo!("核对两端范围及版本，按路径生成确定的新增和删除，写出变化与校验摘要")
    }

    fn apply_module_patch_inner(&self, _before: &Archive, patch: &Archive) -> pi_result::Result<Archive> {
        validate_module_archive(patch, self.limits).map_err(patch_error)?;
        todo!("验证两端身份及基础摘要，重放目录与文件增删，重建父下标并核对目标摘要")
    }
}

fn validate_module_archive(archive: &Archive, _limits: ArchiveLimits) -> Result<(), ArchiveError> {
    // 完成档案头、记录顺序、路径及预算的校验后再接收新增类别。现有通用入口在此期间
    // 返回类别错误，使手工构造或解码所得的新增档案也遵守原错误出口。
    Err(ArchiveError::Kind(archive.kind))
}
