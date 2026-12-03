// 未调用的闭包只用于编译期核对私有状态的字段和变体。落实各入口时由实际读取与构造取代。
impl SourceSession {
    fn content_inner(&self, _file_id: u64) -> Option<FileContent<'_>> {
        let _ = &self.files;
        let _ = |state: FileState| {
            let FileState {
                published: _published,
                unpublished,
            } = state;
            match unpublished {
                Some(UnpublishedContent::Receiving {
                    input: _input,
                    expected_bytes: _expected_bytes,
                }) => {}
                Some(UnpublishedContent::InvalidUtf8 {
                    revision: _revision,
                    valid_up_to: _valid_up_to,
                    error_len: _error_len,
                }) => {}
                Some(UnpublishedContent::Unavailable {
                    revision: _revision,
                    reason: _reason,
                }) => {}
                None => {}
            }
        };
        todo!("按已登记的 Rust 文件借用最新状态与最近成功发布的共享源码")
    }

    fn begin_inner(
        &mut self,
        _version: FileVersion,
        expected_bytes: Option<u32>,
    ) -> Result<(), SourceSessionError> {
        let _ = self.byte_limit;
        let _ = |input| UnpublishedContent::Receiving {
            input,
            expected_bytes,
        };
        todo!("校验文件及版本后开始接收，同版同长度的重复开始保留原接收")
    }

    fn push_chunk_inner(
        &mut self,
        _version: FileVersion,
        _offset: u32,
        _bytes: &[u8],
    ) -> Result<u32, SourceSessionError> {
        todo!("在对应活动版本的文件接收中追加或重放字节")
    }

    fn finish_inner(
        &mut self,
        version: FileVersion,
    ) -> Result<Arc<SourceText>, SourceSessionError> {
        let _ = |valid_up_to, error_len| UnpublishedContent::InvalidUtf8 {
            revision: version.revision,
            valid_up_to,
            error_len,
        };
        todo!("尝试完成接收并发布同版源码，保留尚未收齐的接收或记录无效 UTF-8")
    }

    fn submit_inner(
        &mut self,
        _version: FileVersion,
        _bytes: Vec<u8>,
    ) -> Result<Arc<SourceText>, SourceSessionError> {
        todo!("校验完整输入并发布成功文本，或按原字节比较已发布版本的重放")
    }

    fn mark_unavailable_inner(
        &mut self,
        version: FileVersion,
        reason: String,
    ) -> Result<(), SourceSessionError> {
        let _ = || UnpublishedContent::Unavailable {
            revision: version.revision,
            reason,
        };
        todo!("结束对应版本的接收，记录宿主报告的原因并保留已发布文本")
    }
}

impl SourceSessionError {
    fn fmt_inner(&self, _f: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("显示文件身份、版本冲突或原始源码输入错误")
    }
}
