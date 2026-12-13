//! The text editor's files: which files open as text, decoding and encoding them back byte for byte (UTF-8,
//! UTF-16 in either byte order, Latin-1; LF, CRLF or CR line endings), the 20 MB and binary limits with the
//! messages that explain them, saving that keeps permissions and edits links at their target, noticing a file
//! that changed elsewhere since it was opened, and the status line.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::fileops::{FileIssue, display_name, reason};

/// Files larger than this aren't opened.
pub const SIZE_LIMIT: u64 = 20 * 1024 * 1024;

/// How much of a file is looked at to tell text from binary.
pub const SNIFF_BYTES: usize = 8192;

/// "“big.log” is larger than 20 MB, too big to edit here."
pub fn too_big_message(name: &str) -> String {
    format!("“{name}” is larger than {} MB, too big to edit here.", SIZE_LIMIT / 1_048_576)
}

/// "“blob” doesn't look like a text file, so it wasn't opened for editing."
pub fn not_text_message(name: &str) -> String {
    format!("“{name}” doesn't look like a text file, so it wasn't opened for editing.")
}

/// The question before saving over a file that changed elsewhere: (message, details). Its buttons are
/// "Save Anyway" and "Cancel".
pub fn changed_elsewhere_alert(name: &str) -> (String, String) {
    (format!("“{name}” changed since you opened it."), "Saving replaces those changes with yours.".to_string())
}

/// The question before closing with unsaved changes: (message, details). Its buttons are "Save", "Cancel" and
/// "Don't Save".
pub fn unsaved_changes_alert(name: &str) -> (String, String) {
    (
        format!("Do you want to save the changes to “{name}”?"),
        "Your changes will be lost if you don't save them.".to_string(),
    )
}

// MARK: Encodings and line endings

/// A text encoding the editor reads and writes back unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8 { bom: bool },
    /// UTF-16 with its byte-order mark, little-endian (FF FE) or big-endian (FE FF).
    Utf16Le,
    Utf16Be,
    /// ISO 8859-1: every byte is a character, so any 8-bit file opens and saves byte for byte.
    Latin1,
}

impl Encoding {
    /// The status line's name: "UTF-8", "UTF-16" or "Latin-1".
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 { .. } => "UTF-8",
            Encoding::Utf16Le | Encoding::Utf16Be => "UTF-16",
            Encoding::Latin1 => "Latin-1",
        }
    }
}

/// The line breaks a file uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
    /// More than one kind: the text is kept exactly as it is.
    Mixed,
}

impl LineEnding {
    /// The status line's name: "LF", "CRLF", "CR" or "Mixed".
    pub fn name(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
            LineEnding::Cr => "CR",
            LineEnding::Mixed => "Mixed",
        }
    }

    /// The line endings `text` uses (LF when it has no line breaks).
    pub fn detect(text: &str) -> LineEnding {
        let bytes = text.as_bytes();
        let (mut lf, mut crlf, mut cr) = (false, false, false);
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                    crlf = true;
                    i += 1;
                }
                b'\r' => cr = true,
                b'\n' => lf = true,
                _ => {}
            }
            i += 1;
        }
        match (lf, crlf, cr) {
            (_, false, false) => LineEnding::Lf,
            (false, true, false) => LineEnding::CrLf,
            (false, false, true) => LineEnding::Cr,
            _ => LineEnding::Mixed,
        }
    }
}

/// A file's text, ready for the editor: line breaks are `\n` (except in a Mixed file), and the encoding and
/// line endings to write it back with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
    pub line_ending: LineEnding,
}

/// Whether the first bytes look binary: a NUL, or many control characters other than tab, line breaks, form
/// feed, backspace and escape.
pub fn looks_binary(head: &[u8]) -> bool {
    let head = &head[..head.len().min(SNIFF_BYTES)];
    if head.contains(&0) {
        return true;
    }
    let controls = head
        .iter()
        .filter(|&&b| (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0c | 0x08 | 0x1b)) || b == 0x7f)
        .count();
    controls * 10 > head.len()
}

/// The text and how to write it back, or None for a file that looks binary.
pub fn decode(bytes: &[u8]) -> Option<Decoded> {
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        (decode_utf16(rest, u16::from_le_bytes)?, Encoding::Utf16Le)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        (decode_utf16(rest, u16::from_be_bytes)?, Encoding::Utf16Be)
    } else if looks_binary(bytes) {
        return None;
    } else if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (std::str::from_utf8(rest).ok()?.to_string(), Encoding::Utf8 { bom: true })
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        (text.to_string(), Encoding::Utf8 { bom: false })
    } else {
        (bytes.iter().map(|&b| b as char).collect(), Encoding::Latin1)
    };
    let line_ending = LineEnding::detect(&text);
    let text = match line_ending {
        LineEnding::CrLf => text.replace("\r\n", "\n"),
        LineEnding::Cr => text.replace('\r', "\n"),
        LineEnding::Lf | LineEnding::Mixed => text,
    };
    Some(Decoded { text, encoding, line_ending })
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let units = pairs.iter().map(|&pair| unit(pair));
    char::decode_utf16(units).collect::<Result<String, _>>().ok()
}

/// The bytes to save: `text` with its line endings and encoding put back. Characters Latin-1 can't hold are
/// refused rather than lost.
pub fn encode(text: &str, encoding: Encoding, line_ending: LineEnding) -> Result<Vec<u8>, FileIssue> {
    let text = match line_ending {
        LineEnding::Mixed => text.to_string(),
        uniform => {
            let plain = text.replace("\r\n", "\n").replace('\r', "\n");
            match uniform {
                LineEnding::CrLf => plain.replace('\n', "\r\n"),
                LineEnding::Cr => plain.replace('\n', "\r"),
                _ => plain,
            }
        }
    };
    Ok(match encoding {
        Encoding::Utf8 { bom } => {
            let mut out = if bom { vec![0xEF, 0xBB, 0xBF] } else { Vec::new() };
            out.extend_from_slice(text.as_bytes());
            out
        }
        Encoding::Utf16Le => [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        Encoding::Utf16Be => [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect(),
        Encoding::Latin1 => text
            .chars()
            .map(|c| u8::try_from(u32::from(c)).ok())
            .collect::<Option<Vec<u8>>>()
            .ok_or_else(|| {
                FileIssue("Some characters can't be saved in Latin-1. Remove them, or save a copy in UTF-8.".to_string())
            })?,
    })
}

/// A whole file's bytes as editor text, with the size and binary checks and their messages. Remote callers
/// use this on what they downloaded.
pub fn open_bytes(name: &str, bytes: &[u8]) -> Result<Decoded, FileIssue> {
    if bytes.len() as u64 > SIZE_LIMIT {
        return Err(FileIssue(too_big_message(name)));
    }
    decode(bytes).ok_or_else(|| FileIssue(not_text_message(name)))
}

// MARK: Which files are text

/// Extensions that always open in the editor: plain text, Markdown, source code, scripts (Windows ones too),
/// configuration, JSON, YAML, XML, CSV and logs.
const TEXT_EXTENSIONS: &[&str] = &[
    // Plain text and documents
    "txt", "text", "md", "markdown", "mdown", "rst", "adoc", "asciidoc", "org", "tex", "bib", "log", "nfo", "rtf",
    "srt", "vtt", "diff", "patch", "csv", "tsv", "todo",
    // Data and configuration
    "json", "jsonc", "json5", "jsonl", "ndjson", "geojson", "yaml", "yml", "toml", "ini", "cfg", "conf", "config",
    "cnf", "properties", "env", "plist", "xml", "xsd", "xsl", "xslt", "dtd", "svg", "lock", "editorconfig",
    "gitignore", "gitattributes", "gitmodules", "dockerignore", "npmrc", "service", "socket", "timer", "mount",
    "desktop", "rules", "list", "repo", "pem", "crt", "csr", "pub", "asc",
    // Web
    "html", "htm", "xhtml", "css", "scss", "sass", "less", "js", "mjs", "cjs", "jsx", "ts", "tsx", "mts", "cts",
    "vue", "svelte", "astro", "graphql", "gql", "php", "erb", "ejs", "hbs", "mustache", "liquid", "twig",
    // Source code
    "swift", "rs", "c", "h", "cc", "cpp", "cxx", "c++", "hpp", "hh", "hxx", "inl", "m", "mm", "java", "kt", "kts",
    "scala", "sc", "groovy", "gradle", "go", "py", "pyw", "pyi", "rb", "rake", "gemspec", "pl", "pm", "t", "lua",
    "r", "jl", "sql", "dart", "zig", "nim", "ex", "exs", "erl", "hrl", "hs", "lhs", "ml", "mli", "fs", "fsx",
    "fsi", "clj", "cljs", "cljc", "edn", "el", "lisp", "scm", "rkt", "elm", "purs", "v", "sv", "svh", "vhd",
    "vhdl", "asm", "s", "proto", "thrift", "cmake", "mk", "mak", "make", "ninja", "bzl", "bazel", "nix", "tf",
    "tfvars", "hcl", "d", "cs", "csx", "vb", "f", "f90", "for", "pas", "ada", "cob", "tcl", "awk", "sed",
    // Shell scripts
    "sh", "bash", "zsh", "fish", "ksh", "csh", "tcsh", "command", "tool", "bashrc", "zshrc", "profile",
    // Windows
    "bat", "cmd", "ps1", "psm1", "psd1", "ps1xml", "vbs", "vba", "wsf", "reg", "inf", "url", "sln", "csproj",
    "vbproj", "fsproj", "vcxproj", "filters", "props", "targets", "manifest", "xaml", "resx", "nuspec",
    "iss", "nsi", "ahk", "au3",
];

/// Extensions that never open in the editor: images, documents, archives, media, programs and databases.
const BINARY_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "webp", "heic", "heif", "avif", "ico", "icns", "psd", "ai",
    "sketch", "raw", "cr2", "nef", "dng", "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp",
    "pages", "numbers", "epub", "zip", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "tar", "lz", "lzma",
    "cab", "dmg", "iso", "img", "pkg", "deb", "rpm", "apk", "msi", "msix", "appx", "jar", "war", "ear", "exe", "dll",
    "sys", "so", "dylib", "a", "o", "obj", "lib", "pdb", "class", "pyc", "pyo", "wasm", "bin", "mp3",
    "m4a", "aac", "wav", "flac", "ogg", "opus", "aiff", "mid", "midi", "mp4", "m4v", "mov", "avi", "mkv", "webm",
    "wmv", "flv", "sqlite", "sqlite3", "db", "mdb", "accdb", "realm", "ttf", "otf", "woff", "woff2", "eot", "lnk",
    "blend", "fbx", "glb", "stl", "car", "nib", "keychain", "p12", "pfx", "der",
];

/// By extension alone: Some(true) for text types, Some(false) for types that open elsewhere, None when the
/// extension is missing or unfamiliar (the content decides).
pub fn text_by_extension(name: &str) -> Option<bool> {
    let (_, ext) = crate::naming::split_extension(name);
    let ext = ext?.to_ascii_lowercase();
    if TEXT_EXTENSIONS.contains(&ext.as_str()) {
        Some(true)
    } else if BINARY_EXTENSIONS.contains(&ext.as_str()) {
        Some(false)
    } else {
        None
    }
}

/// Whether a file opens in the editor rather than its own app: text types by extension, and files without a
/// known type whose first bytes look like text. `sniff` reads the first bytes, and is only called when needed.
pub fn is_text(name: &str, sniff: impl FnOnce() -> Option<Vec<u8>>) -> bool {
    if let Some(known) = text_by_extension(name) {
        return known;
    }
    sniff().is_some_and(|head| decode(&head[..head.len().min(SNIFF_BYTES)]).is_some() || utf8_cut_short(&head))
}

/// A sniffed head can end in the middle of a UTF-8 character; that still reads as text.
fn utf8_cut_short(head: &[u8]) -> bool {
    let head = &head[..head.len().min(SNIFF_BYTES)];
    !looks_binary(head) && (1..4).any(|cut| head.len() > cut && std::str::from_utf8(&head[..head.len() - cut]).is_ok())
}

/// [`is_text`] for a file on this computer.
pub fn is_local_text(path: &Path) -> bool {
    is_text(&display_name(path), || {
        let mut head = Vec::with_capacity(SNIFF_BYTES);
        fs::File::open(path).ok()?.take(SNIFF_BYTES as u64).read_to_end(&mut head).ok()?;
        Some(head)
    })
}

// MARK: Versions and saving

/// What a file looked like when it was opened or saved, to notice changes made elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileVersion {
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// SHA-256 of the content, when known: catches a change that kept the size and the time stamp.
    pub digest: Option<[u8; 32]>,
}

impl FileVersion {
    /// From a size and time stamp alone (as an SFTP server reports them).
    pub fn from_attributes(size: u64, modified: Option<SystemTime>) -> Self {
        FileVersion { size, modified, digest: None }
    }

    /// From the file's metadata and the bytes it holds.
    pub fn of(meta: &fs::Metadata, bytes: &[u8]) -> Self {
        FileVersion { size: meta.len(), modified: meta.modified().ok(), digest: Some(digest(bytes)) }
    }

    /// Whether `current` is a different version (digests are compared only when both have one).
    pub fn differs_from(&self, current: &FileVersion) -> bool {
        self.size != current.size
            || self.modified != current.modified
            || matches!((self.digest, current.digest), (Some(a), Some(b)) if a != b)
    }
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// A file on this computer open in the editor. A link is edited at its target, so saving never replaces the
/// link with a copy.
#[derive(Debug, Clone)]
pub struct LocalTextFile {
    /// The file itself, links resolved.
    pub path: PathBuf,
    pub name: String,
    version: Option<FileVersion>,
}

impl LocalTextFile {
    /// Opens `path` (following links), refusing folders, files over 20 MB and files that look binary.
    pub fn open(path: &Path) -> Result<(LocalTextFile, Decoded), FileIssue> {
        let target = crate::paths::canonical(path).map_err(|e| FileIssue::io(&e, path))?;
        let name = display_name(&target);
        let meta = fs::metadata(&target).map_err(|e| FileIssue::io(&e, &target))?;
        if meta.is_dir() {
            return Err(FileIssue(format!("“{name}” is a folder.")));
        }
        if meta.len() > SIZE_LIMIT {
            return Err(FileIssue(too_big_message(&name)));
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        fs::File::open(&target)
            .and_then(|f| f.take(SIZE_LIMIT + 1).read_to_end(&mut bytes))
            .map_err(|e| FileIssue::io(&e, &target))?;
        let decoded = open_bytes(&name, &bytes)?;
        let version = Some(FileVersion::of(&meta, &bytes));
        Ok((LocalTextFile { path: target, name, version }, decoded))
    }

    /// The window's subtitle, and the key for finding an already open editor tab.
    pub fn location(&self) -> String {
        self.path.display().to_string()
    }

    /// The version last opened or saved.
    pub fn version(&self) -> Option<&FileVersion> {
        self.version.as_ref()
    }

    /// Whether someone changed the file since it was opened or last saved. A file that is gone counts as
    /// unchanged: saving simply writes it again.
    pub fn changed_elsewhere(&self) -> bool {
        let (Some(known), Ok(meta)) = (&self.version, fs::metadata(&self.path)) else { return false };
        let quick = FileVersion::from_attributes(meta.len(), meta.modified().ok());
        if known.differs_from(&quick) {
            return true;
        }
        match fs::read(&self.path) {
            Ok(bytes) => known.digest.is_some_and(|d| d != digest(&bytes)),
            Err(_) => false,
        }
    }

    /// Saves `bytes` (from [`encode`]): written in full next to the file, then renamed over it, keeping its
    /// permissions. Ask with [`changed_elsewhere_alert`] first when [`LocalTextFile::changed_elsewhere`].
    pub fn save(&mut self, bytes: &[u8]) -> Result<(), FileIssue> {
        write_replacing(&self.path, bytes)?;
        self.version = fs::metadata(&self.path).ok().map(|meta| FileVersion::of(&meta, bytes));
        Ok(())
    }
}

#[cfg(windows)]
/// Puts `part` in `path`'s place, keeping `path`'s access list and attributes (Windows' own replace).
fn replace_keeping_access(path: &Path, part: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() };
    let (target, source) = (wide(path), wide(part));
    // SAFETY: both are NUL-terminated paths that outlive the call; no backup file and no reserved pointers.
    let ok = unsafe {
        ReplaceFileW(target.as_ptr(), source.as_ptr(), std::ptr::null(), REPLACEFILE_IGNORE_MERGE_ERRORS, std::ptr::null(), std::ptr::null())
    };
    if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

/// Replaces `path` with `bytes`: written under an unguessable name next to it (opened exclusively, so nothing
/// planted there is written through), flushed to disk, given the old file's permissions (and owner and group
/// where allowed), then renamed over it. An interruption never leaves a half-written file under the real name.
pub fn write_replacing(path: &Path, bytes: &[u8]) -> Result<(), FileIssue> {
    let folder = path.parent().unwrap_or(Path::new("/"));
    let name = display_name(path);
    let old = fs::metadata(path).ok();
    let tag: String = (0..8).map(|_| char::from_digit(rand::random::<u32>() % 16, 16).unwrap_or('0')).collect();
    let part = folder.join(format!(".{name}.{tag}.herbsterminal-part"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A new file gets the usual permissions (the umask applies); an existing one gets its own below.
        options.mode(if old.is_some() { 0o600 } else { 0o666 });
    }
    let written = (|| {
        let mut file = options.open(&part)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            if let Some(meta) = &old {
                let _ = std::os::unix::fs::chown(&part, Some(meta.uid()), Some(meta.gid()));
                fs::set_permissions(&part, fs::Permissions::from_mode(meta.mode() & 0o7777))?;
            }
        }
        // Windows' own replace keeps the original's access list and attributes, as the Mac keeps its mode above.
        #[cfg(windows)]
        if old.is_some() {
            return replace_keeping_access(path, &part);
        }
        fs::rename(&part, path)
    })();
    written.map_err(|e| {
        let _ = fs::remove_file(&part);
        FileIssue(format!("“{name}” couldn't be saved: {}", reason(&e)))
    })
}

// MARK: Status line

/// What the status line shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// 1-based line and column of the caret.
    pub line: usize,
    pub column: usize,
    pub lines: usize,
    pub encoding: &'static str,
    pub line_ending: &'static str,
}

impl Status {
    /// For editor text (line breaks `\n`) and a caret given as a character index.
    pub fn new(text: &str, caret: usize, encoding: Encoding, line_ending: LineEnding) -> Status {
        let before: String = text.chars().take(caret).collect();
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |last| last.chars().count()) + 1;
        let lines = text.matches('\n').count() + 1;
        Status { line, column, lines, encoding: encoding.name(), line_ending: line_ending.name() }
    }

    /// "Line 3, Column 7 · 12 lines · UTF-8 · LF"
    pub fn text(&self) -> String {
        format!(
            "Line {}, Column {} · {} line{} · {} · {}",
            self.line,
            self.column,
            self.lines,
            if self.lines == 1 { "" } else { "s" },
            self.encoding,
            self.line_ending
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_files_are_recognised_by_type_or_content() {
        for name in ["notes.txt", "README.md", "main.swift", "config.json", "site.yaml", "run.sh", "data.csv", "Info.plist", "lib.rs", "setup.ps1", "build.bat", "App.csproj", "boot.ini", "x.REG"] {
            assert!(is_text(name, || None), "{name}");
        }
        for name in ["photo.png", "paper.pdf", "archive.zip", "setup.exe", "song.mp3"] {
            assert!(!is_text(name, || Some(b"looks like text".to_vec())), "{name}");
        }
        // No extension, or an unfamiliar one: the first bytes decide.
        assert!(is_text("Makefile", || Some(b"all:\n\tcargo build\n".to_vec())));
        assert!(is_text(".bashrc", || Some(b"export A=1\n".to_vec())));
        assert!(is_text("notes.weird", || Some("café ✓".as_bytes().to_vec())));
        assert!(!is_text("blob", || Some(vec![0x7F, 0x45, 0x4C, 0x46, 0, 0, 1])));
        assert!(!is_text("controls", || Some(vec![1, 2, 3, 4, 5, 6, 7, b'a'])));
        assert!(!is_text("unreadable", || None));
        // A sniffed head that stops inside a UTF-8 character is still text.
        let mut head = "é".repeat(SNIFF_BYTES / 2).into_bytes();
        head.truncate(SNIFF_BYTES - 1);
        head.push(0xC3);
        assert!(is_text("long", || Some(head)));
    }

    #[test]
    fn encodings_and_line_endings_round_trip_byte_for_byte() {
        let mut utf16le = vec![0xFF, 0xFE];
        utf16le.extend("UTF-16 text\r\nline 2".encode_utf16().flat_map(u16::to_le_bytes));
        let mut utf16be = vec![0xFE, 0xFF];
        utf16be.extend("big ✓ endian\n".encode_utf16().flat_map(u16::to_be_bytes));
        let samples: Vec<(Vec<u8>, &str, &str)> = vec![
            (b"plain ascii\r\nwith CRLF\r\n".to_vec(), "UTF-8", "CRLF"),
            ("UTF-8 ✓ café\n".as_bytes().to_vec(), "UTF-8", "LF"),
            ([&[0xEF, 0xBB, 0xBF][..], "with a mark\n".as_bytes()].concat(), "UTF-8", "LF"),
            (utf16le, "UTF-16", "CRLF"),
            (utf16be, "UTF-16", "LF"),
            (vec![0x63, 0x61, 0x66, 0xE9, 0x0A], "Latin-1", "LF"),
            (b"old mac\rlines\r".to_vec(), "UTF-8", "CR"),
            (b"mixed\r\nand\nboth\r".to_vec(), "UTF-8", "Mixed"),
            (Vec::new(), "UTF-8", "LF"),
        ];
        for (bytes, encoding, ending) in samples {
            let decoded = decode(&bytes).unwrap_or_else(|| panic!("{bytes:?}"));
            assert_eq!((decoded.encoding.name(), decoded.line_ending.name()), (encoding, ending), "{bytes:?}");
            if decoded.line_ending != LineEnding::Mixed {
                assert!(!decoded.text.contains('\r'), "the editor gets plain \\n line breaks");
            }
            assert_eq!(encode(&decoded.text, decoded.encoding, decoded.line_ending).unwrap(), bytes);
        }
        assert_eq!(decode(&[0x00, 0x01, 0x02]), None);
        assert_eq!(decode(&[0xFF, 0xFE, 0x00]), None, "odd-length UTF-16");
        assert_eq!(decode(&[0xFF, 0xFE, 0x00, 0xD8]), None, "a lone surrogate");
        // New lines typed in a CRLF file get CRLF; Latin-1 refuses what it can't hold.
        assert_eq!(encode("a\nb", Encoding::Utf8 { bom: false }, LineEnding::CrLf).unwrap(), b"a\r\nb");
        assert_eq!(encode("é", Encoding::Latin1, LineEnding::Lf).unwrap(), [0xE9]);
        assert_eq!(
            encode("✓", Encoding::Latin1, LineEnding::Lf),
            Err(FileIssue("Some characters can't be saved in Latin-1. Remove them, or save a copy in UTF-8.".into()))
        );
    }

    #[test]
    fn big_and_binary_files_are_refused_with_reasons() {
        assert_eq!(open_bytes("blob", &[1, 0, 2]), Err(FileIssue("“blob” doesn't look like a text file, so it wasn't opened for editing.".into())));
        let big = vec![b'a'; SIZE_LIMIT as usize + 1];
        assert_eq!(open_bytes("big.log", &big), Err(FileIssue("“big.log” is larger than 20 MB, too big to edit here.".into())));
        assert!(open_bytes("ok.txt", &big[..SIZE_LIMIT as usize]).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn local_saves_keep_permissions_and_edit_through_links() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let file = root.join("script.sh");
        fs::write(&file, "echo hi\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
        let link = root.join("link.sh");
        std::os::unix::fs::symlink(&file, &link).unwrap();

        let (mut opened, decoded) = LocalTextFile::open(&link).unwrap();
        assert_eq!(decoded.text, "echo hi\n");
        assert_eq!((opened.name.as_str(), opened.location()), ("script.sh", file.display().to_string()));
        assert!(!opened.changed_elsewhere());
        let before = opened.version().cloned().unwrap();
        opened.save(b"echo bye, with more text\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "echo bye, with more text\n");
        assert_eq!(fs::read_link(&link).unwrap(), file, "the link is still a link");
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o7777, 0o750);
        assert!(opened.version().unwrap().differs_from(&before));
        assert!(!opened.changed_elsewhere(), "our own save isn't a change made elsewhere");
        let names: Vec<_> = fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 2, "no temporary file is left: {names:?}");

        // A change made by someone else is noticed, even one that keeps the size and the time stamp.
        let stamp = fs::metadata(&file).unwrap().modified().unwrap();
        fs::write(&file, "echo BYE, with more text\n").unwrap();
        fs::File::options().write(true).open(&file).unwrap().set_modified(stamp).unwrap();
        assert!(opened.changed_elsewhere());
        assert_eq!(changed_elsewhere_alert("script.sh").0, "“script.sh” changed since you opened it.");
    }

    #[cfg(unix)]
    #[test]
    fn opening_refuses_folders_big_files_and_binaries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(LocalTextFile::open(root).unwrap_err().0, format!("“{}” is a folder.", display_name(&fs::canonicalize(root).unwrap())));
        let big = root.join("big.log");
        fs::File::create(&big).unwrap().set_len(SIZE_LIMIT + 1).unwrap();
        assert_eq!(LocalTextFile::open(&big).unwrap_err().0, too_big_message("big.log"));
        let elf = root.join("tool");
        fs::write(&elf, [0x7F, b'E', b'L', b'F', 0, 0]).unwrap();
        assert_eq!(LocalTextFile::open(&elf).unwrap_err().0, not_text_message("tool"));
        assert!(!is_local_text(&elf));
        fs::write(root.join("Makefile"), "all:\n").unwrap();
        assert!(is_local_text(&root.join("Makefile")));
    }

    #[test]
    fn the_status_line_reads_like_the_mac_editor() {
        let text = "first\nsecond line\nthird";
        let utf8 = Encoding::Utf8 { bom: false };
        assert_eq!(Status::new(text, 0, utf8, LineEnding::Lf).text(), "Line 1, Column 1 · 3 lines · UTF-8 · LF");
        assert_eq!(Status::new(text, 9, utf8, LineEnding::CrLf).text(), "Line 2, Column 4 · 3 lines · UTF-8 · CRLF");
        assert_eq!(Status::new(text, 999, Encoding::Latin1, LineEnding::Lf).text(), "Line 3, Column 6 · 3 lines · Latin-1 · LF");
        assert_eq!(Status::new("é✓", 2, Encoding::Utf16Le, LineEnding::Cr).text(), "Line 1, Column 3 · 1 line · UTF-16 · CR");
        assert_eq!(unsaved_changes_alert("a.md").0, "Do you want to save the changes to “a.md”?");
    }
}
