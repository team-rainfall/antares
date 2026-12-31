# 许可证与第三方声明

- 项目自身许可证（GNU GPL v3.0）位于仓库根目录的 `LICENSE`。
- `THIRD_PARTY_LICENSES.txt` 是完整、可直接分发的纯文本第三方许可证与版权声明合集。
- `third-party.json` 是内置在应用程序“关于 → 许可证”页面中的同一份数据，按组件去重保存许可证全文。
- `system/` 保存 Qt、libarchive、7-Zip、zlib/zlib-ng、bzip2、XZ Utils、Zstandard、GCC 运行库与 MinGW-w64 运行时的原始许可证文本。
- `spdx/` 保存 crate 未随包附带独立 LICENSE 文件时使用的标准 SPDX 许可证文本。

更新 Rust 依赖、随附组件或系统许可证文本后，运行以下命令重新生成 JSON 与文本合集：

```sh
python3 scripts/generate-licenses.py
```

`third-party.json` 在构建时由 `build.rs` 嵌入程序；安装包会在 `licenses/` 与文档目录中附带 `LICENSE`、`THIRD_PARTY_LICENSES.txt` 及上述原始许可证文本。
