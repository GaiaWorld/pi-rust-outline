impl<C: Codec> Serializer<C> {
    fn capture_inner(&self, _input: ArchiveInput<'_>) -> Result<Archive, ArchiveError> {
        let _ = self.limits;
        let _ = crate::comments::CommentOwner::archive_location;
        todo!("从实际已验证的视图捕获平坦档案")
    }

    fn encode_inner(&self, _archive: &Archive) -> Result<Vec<u8>, CodecError<C::Error>> {
        todo!("校验档案后调用同一编解码器并限制完整输出")
    }

    fn decode_inner(
        &self,
        _input: &[u8],
        _expected: Option<ArchiveKind>,
    ) -> Result<Archive, CodecError<C::Error>> {
        todo!("限制输入后用同一编解码器解码并复核结构")
    }
}

impl Archive {
    fn source_text_inner(&self, _span: ArchiveSpan) -> Option<&str> {
        todo!("在原文表读取合法 UTF-8 半开范围")
    }

    fn bind_syntax_inner<'a>(
        &'a self,
        _file: u32,
        _parsed: &'a ParsedFile,
        _index: &'a CommentIndex,
    ) -> Result<ArchiveBinding<'a, ParsedFile>, ArchiveError> {
        todo!("一次核对匹配的整文件语法视图")
    }

    fn bind_outline_inner<'a>(
        &'a self,
        _file: u32,
        _outline: &'a FileOutline,
        _index: &'a CommentIndex,
    ) -> Result<ArchiveBinding<'a, FileOutline>, ArchiveError> {
        todo!("一次核对匹配的整文件大纲")
    }
}

impl<'a> ArchiveBinding<'a, ParsedFile> {
    fn syntax_owner_inner(&self, _record: u32) -> Result<Option<SyntaxElement<'a>>, ArchiveError> {
        let _ = (self.archive, self.file, self.view, self.index);
        todo!("在已核对语法视图按范围、深度和种类确认归属")
    }
}

impl<'a> ArchiveBinding<'a, FileOutline> {
    fn outline_owner_inner(&self, _record: u32) -> Result<Option<OutlineNode<'a>>, ArchiveError> {
        todo!("在已核对大纲按范围、深度和种类确认归属")
    }
}

impl ArchiveError {
    fn fmt_inner(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("保留档案校验错误类别及位置")
    }
}

impl<E: fmt::Display> CodecError<E> {
    fn fmt_inner(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("显示档案或原编解码器错误")
    }
}

impl<E: std::error::Error + 'static> CodecError<E> {
    fn source_inner(&self) -> Option<&(dyn std::error::Error + 'static)> {
        todo!("借用结构化的实际错误")
    }
}

#[cfg(feature = "json")]
fn json_encode_inner(
    _archive: &Archive,
    _output: &mut dyn io::Write,
) -> Result<(), serde_json::Error> {
    todo!("以 serde_json 把档案编码到已限制的写入器")
}

#[cfg(feature = "json")]
fn json_decode_inner(_input: &[u8]) -> Result<Archive, serde_json::Error> {
    todo!("以 serde_json 回读完整 JSON 数据")
}
