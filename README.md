# pi-rust-outline

用于生成和比较 Rust 源码的具体语法树（CST）和模块大纲（module outline）。目标平台为 Linux、Windows 和 `wasm32-unknown-unknown`，库自身使用 Rust 2021。

## 当前可用范围

当前版本提供源码输入接口（API）的骨架，用于核对类型、签名和用法。运行尚待实现的操作会触发 `todo!`。

## 源码输入

- 文件版本（file version）用 `source::FileVersion` 表示，由调用方在自己的会话（session）内分配。
- 整文件入口为 `source::SourceText::from_bytes`。分块入口为 `source::FileInput` 的 `begin`、`push_chunk` 和 `finish`。
- 源码位置（source span）以原始 UTF-8 字节为单位，由 `SourceText::span` 验证。`SourceText::slice` 从同一文件版本借用位置对应的文本。

当前骨架使用 Rust 标准库（standard library），无需启用 Cargo 功能开关（feature）。
