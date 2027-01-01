use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BackendKind {
    LibArchive = 0,
    SevenZip = 1,
    RustZip = 2,
    RustTar = 3,
    SevenTurbo,
    Pigzpp,
    Rar,
    ArcMax,
    Xp3,
    AppImage,
    Flatpak,
    Asar,
    Isomage,
}

impl Default for BackendKind {
    fn default() -> Self {
        Self::LibArchive
    }
}

impl BackendKind {
    pub(super) const ALL: [BackendKind; 13] = [
        BackendKind::RustZip,
        BackendKind::RustTar,
        BackendKind::SevenTurbo,
        BackendKind::Rar,
        BackendKind::Pigzpp,
        BackendKind::ArcMax,
        BackendKind::Xp3,
        BackendKind::AppImage,
        BackendKind::Flatpak,
        BackendKind::Asar,
        BackendKind::Isomage,
        BackendKind::LibArchive,
        BackendKind::SevenZip,
    ];

    pub(super) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "sevenz-turbo" => Some(Self::SevenTurbo),
            "rar-rs" => Some(Self::Rar),
            "pigzpp" => Some(Self::Pigzpp),
            "arcmax" => Some(Self::ArcMax),
            "xp3" | "xp3-tool" | "xp3-rs" => Some(Self::Xp3),
            "appimage" | "squashfs" => Some(Self::AppImage),
            "flatpak" => Some(Self::Flatpak),
            "asar" | "electron-asar" | "electron_asar" => Some(Self::Asar),
            "isomage" | "iso" | "wim" => Some(Self::Isomage),
            "libarchive" => Some(BackendKind::LibArchive),
            "sevenzip" | "7z" | "7zip" => Some(BackendKind::SevenZip),
            "rust-zip" | "rust_zip" | "rustzip" => Some(BackendKind::RustZip),
            "rust-tar" | "rust_tar" | "rusttar" => Some(BackendKind::RustTar),
            _ => None,
        }
    }

    pub(super) fn bit(self) -> u16 {
        1u16 << (self as u8)
    }
}

mod arc;
mod asar;
mod dmg;
mod flatpak;
mod isomage;
mod native;
mod pigzpp;
mod rar;
mod rust_zip;
mod sevenzip;
mod squashfs;
mod tar;
mod turbo;
mod xp3;
use native::{merge_listing_entries, write_archive_file};
use rust_zip::enrich_native_zip;
use sevenzip::{list_seven_zip, save_external};
pub(super) use sevenzip::{seven_zip, seven_zip_available};

pub(super) struct Create<'a> {
    pub output: &'a str,
    pub workspace: &'a Path,
    pub format: &'a str,
    pub container: &'a str,
    pub roots: &'a [(String, String, bool)],
    pub entries: &'a [Value],
    pub level: Option<i32>,
    pub password: &'a str,
    pub hidden: bool,
}
impl Create<'_> {
    fn encrypted(&self) -> bool {
        self.hidden || !self.password.is_empty()
    }
}

pub(super) trait Backend: Sync {
    fn accepts(&self, _header: &[u8], _multipart: bool) -> bool {
        true
    }
    fn accepts_file(&self, _path: &str, header: &[u8], multipart: bool) -> bool {
        self.accepts(header, multipart)
    }
    fn list(&self, path: &str, password: &str, job: Option<&Job>) -> AResult<Listing>;
    fn verify_encrypted(&self, listing: &Listing, entry: &Value, password: &str) -> AResult<()> {
        sevenzip::verify_encrypted(listing, entry, password)
    }
    fn extract(
        &self,
        listing: &Listing,
        items: &[Value],
        destination: &str,
        password: &str,
        job: Option<&Job>,
    ) -> AResult<()>;
    // None means this backend does not write the requested format/options.
    fn create(&self, _: &Create<'_>) -> Option<AResult<()>> {
        None
    }
}
impl BackendKind {
    pub(super) fn driver(self) -> &'static dyn Backend {
        match self {
            Self::Pigzpp => &pigzpp::Pigzpp,
            Self::LibArchive => &native::Native,
            Self::SevenZip => &sevenzip::Cli,
            Self::RustZip => &rust_zip::RustZip,
            Self::RustTar => &tar::Tar,
            Self::SevenTurbo => &turbo::Turbo,
            Self::Rar => &rar::Rar,
            Self::ArcMax => &arc::ArcMax,
            Self::Xp3 => &xp3::Xp3,
            Self::AppImage => &squashfs::AppImage,
            Self::Flatpak => &flatpak::Flatpak,
            Self::Asar => &asar::Asar,
            Self::Isomage => &isomage::Isomage,
        }
    }
}
fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4)
}
