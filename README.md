# Rainfall Antares

Rainfall Antares 是一款使用 Rust 归档引擎与 Qt 6 / QML 构建的归档管理器，支持 Linux 与 Windows。

## 功能简介

- 浏览、解压、创建和编辑 ZIP、7z、RAR、ARC、XP3、TAR、tar.gz、tar.bz2、tar.xz、tar.zst 等常见归档。
- 只读查看 AppImage / SquashFS 镜像和 Flatpak 单文件包。
- 支持完整性测试、密码、分卷归档、同名冲突处理、进度显示与任务取消。
- 提供搜索、排序、列管理、缩略图、内置图片查看器、归档与项目属性、校验和及性能测试。
- 支持简体中文、繁體中文和 English，可排序或禁用各归档后端。

## 构建流程

### 依赖

- Rust 1.95 或更新版本（含 Cargo）、C/C++23 编译器、Python 3、`pkg-config`
- Qt 6.5 或更新版本：Qml、Quick、QuickControls2、Svg、Multimedia 以及 `qmake6`
- libarchive 与 zlib 开发包
- `7z`（运行测试、编辑归档及部分旧格式操作需要）
- 查看 Flatpak 单文件包需要系统提供 `flatpak` 与 `ostree`

### 构建与测试

```sh
make -j
./build/rainfall-antares
make test
```

构建产物为 `build/rainfall-antares`，也可在命令后传入归档路径直接打开。安装到指定目录可运行：

```sh
make install DESTDIR=/path/to/stage PREFIX=/usr
```

清理构建目录使用 `make clean`，同时清理 Windows 交叉编译依赖使用 `make distclean`。

### Linux 打包

在项目根目录执行对应目标，产物统一输出到 `dist/`：

```sh
make tar.gz       # dist/rainfall-antares-0.1.0-linux-$(uname -m).tar.gz
make appimage     # dist/rainfall-antares-0.1.0-$(uname -m).AppImage
make arch         # dist/rainfall-antares-0.1.0-1-$(uname -m).pkg.tar.zst
make flatpak      # dist/rainfall-antares-0.1.0-$(uname -m).flatpak
make dist         # 依次生成以上四种安装包
```

- AppImage 构建还需要 `appimagetool`、`mksquashfs`、`readelf` 和 Qt 6 的 `qmake`。
- Arch Linux 打包需要 `makepkg`，并以普通用户运行；所需依赖列在自动生成的 PKGBUILD 中。
- Flatpak 打包需要 `flatpak`、`flatpak-builder` 和 Flathub 远程仓库；清单使用 `org.kde.Platform` / `org.kde.Sdk` 6.10 与 Rust 扩展。安装本地捆绑包可运行 `make flatpak-install`。

### Windows 交叉编译

在 Linux 上交叉编译 64 位 Windows 版本需要：

- Rust 目标：`rustup target add x86_64-pc-windows-gnu`
- `x86_64-w64-mingw32-gcc` / `g++`、`ar` 与 `pkg-config`
- 交叉编译版 zlib、bzip2、xz 静态库（`libz.a`、`libbz2.a`、`liblzma.a`）
- `curl`、`7z`、`zstd`
- `makensis`（NSIS 3）
- 宿主 Qt 6 工具（`qmake6`、`moc`、`rcc`）；宿主 Qt 与目标 Qt 版本不一致时还需要 `wine`

```sh
make windows
make windows-dist
```

构建统一使用 MSVCRT，并自动准备静态 libarchive、MSVCRT 版 Qt 与 MinGW 运行时。`make windows` 生成 `build/windows-x86_64/deploy/rainfall-antares.exe` 及完整运行库；`make windows-dist` 输出安装程序 `dist/rainfall-antares-0.1.0-windows-x86_64-setup.exe`。

可选参数：

- `WIN_QT_PREFIX=/path/to/Qt`：使用已有的 MSVCRT 版 Windows Qt，跳过下载
- `SEVENZIP_WINDOWS=/path/to/7z.exe`：将 7-Zip 一并放入部署目录和安装包
- `MSYS2_MINGW64_REPO`：调整 MSVCRT overlay 所用的 MSYS2 仓库地址
- `QT_VERSION`、`QT_BUILD_TAG`、`QT_REPO_BASE`：调整下载的官方 Qt 版本与地址

### GitHub Actions

`.github/workflows/build.yml` 会在推送至 `master` / `main`、创建 `v*` 标签、提交 Pull Request 或手动触发时运行：

- Linux 作业：构建、运行测试并生成 tar.gz 包。
- Windows 作业：使用 MSVCRT mingw-w64 交叉编译并生成 NSIS 安装程序。

构建产物会作为 GitHub Actions Artifacts 上传。

## 版权与许可

- 应用名称：Rainfall Antares
- 版本：`0.1.0 "Silent Realms"`
- 简介：`A simple archive manager with unique features.`
- 版权：`(c)2026 Team Rainfall,Licensed under GPLv3 License.`
- 作者：`Created by Hiyama Rika,Muhuai|An`
- 项目许可证：GPL-3.0-only，全文见根目录 `LICENSE`

第三方组件及其完整许可证文本见 `licenses/THIRD_PARTY_LICENSES.txt`、`licenses/third-party.json` 与 `licenses/system/`，应用内可在“关于 → 许可证”页面查看。
