//! Local library: `library/<title>/<chapter>/<NNN>.<ext>`.
//!
//! Everything imported (CBZ, EPUB, PDF, CBR, folders, MangaDex) ends up in this format,
//! so the rest of the pipeline doesn't need to know where the pages came from.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

use crate::home::{is_image, library_dir, natural_key, slugify};

/// Refuses a title whose folder would be the library itself: its chapters would replace whole titles.
pub fn check_title(title: &str) -> Result<()> {
    ensure!(!slugify(title).is_empty(), "\"{title}\" has no letter or digit to name a library folder: pass another --title");
    Ok(())
}

pub fn title_dir(title: &str) -> PathBuf {
    library_dir().join(slugify(title))
}

/// Chapter number normalized for a folder name (`101`, `101.5`).
pub fn chapter_dir_name(chapter: f64) -> String {
    if chapter.fract() == 0.0 {
        format!("{}", chapter as i64)
    } else {
        format!("{chapter}")
    }
}

/// Finds a chapter number in a file name: `Vinland Saga - Ch. 101.cbz` → 101.
pub fn guess_chapter(name: &str) -> Option<f64> {
    let lower = name.to_lowercase();
    for marker in ["chapitre", "chapter", "chap", "ch.", "ch", "c", "tome", "vol.", "vol", "t", "v"] {
        for (pos, _) in lower.rmatch_indices(marker) {
            // A marker starts a word: the `c` of `scans` or `arc` is not a chapter.
            if lower[..pos].chars().next_back().is_some_and(char::is_alphabetic) {
                continue;
            }
            let rest = lower[pos + marker.len()..].trim_start_matches([' ', '.', '_', '-', '#']);
            if let Some(n) = leading_number(rest) {
                return Some(n);
            }
        }
    }
    let digits: Vec<f64> = lower
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .filter_map(|s| s.trim_matches('.').parse().ok())
        .collect();
    digits.last().copied()
}

fn leading_number(s: &str) -> Option<f64> {
    let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    s[..end].trim_end_matches('.').parse().ok()
}

/// Chapters in the library for a title, sorted.
pub fn chapters(title: &str) -> Result<Vec<(f64, PathBuf)>> {
    let dir = title_dir(title);
    let mut out = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("title not in the library: {}", dir.display()))? {
        let path = entry?.path();
        if let Some(n) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.parse::<f64>().ok()) {
            out.push((n, path));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

pub fn chapter_pages(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut pages: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| is_image(p))
        .collect();
    pages.sort_by_key(|p| natural_key(&p.file_name().unwrap().to_string_lossy()));
    Ok(pages)
}

pub fn list_titles() -> Result<Vec<(String, usize)>> {
    let dir = library_dir();
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        // `.tmp-123`: what an interrupted import left behind.
        if path.is_dir() && !name.starts_with('.') {
            let n = chapters(&name).map(|c| c.len()).unwrap_or(0);
            out.push((name, n));
        }
    }
    out.sort();
    Ok(out)
}

/// Title of an import when `--title` is absent: the file name without its extension, or the
/// whole folder name (a dot in `Dr. Stone` does not start an extension).
pub fn default_title(path: &Path) -> String {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let name = if path.is_dir() { path.file_name() } else { path.file_stem() };
    name.map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "untitled".into())
}

/// Imports a file or folder. Returns the chapters created.
///
/// A folder of images is one chapter; a folder containing archives or
/// subfolders is a series, with each entry becoming a chapter. Nothing is written
/// before every chapter number is known to be used once.
pub fn import(src: &Path, title: &str, chapter: Option<f64>) -> Result<Vec<(f64, usize)>> {
    check_title(title)?;
    let canonical = src.canonicalize().with_context(|| format!("not found: {}", src.display()))?;
    // `.` and `..` have no name of their own.
    let src = if src.file_name().is_some() { src } else { canonical.as_path() };
    if chapter.is_some() && src.is_dir() {
        let entries: Vec<PathBuf> = fs::read_dir(src)?.flatten().map(|e| e.path()).collect();
        if !entries.iter().any(|p| is_image(p)) && entries.iter().any(|p| !is_junk(p) && (p.is_dir() || is_archive(p))) {
            bail!("--chapter applies to a single chapter: {} is a series, its chapter numbers come from the entry names", src.display());
        }
    }
    let found = find_chapters(src, chapter)?;
    for (i, (n, path)) in found.iter().enumerate() {
        // Without a number in the name it is only a guess: not enough to replace what is there.
        if chapter.is_none() && !has_number(path) && chapter_dir(title, *n).exists() {
            bail!(
                "no chapter number in \"{}\", and chapter {} of {} is already in the library: say which chapter it is with --chapter (the same number replaces it)",
                path.file_name().unwrap_or_default().to_string_lossy(),
                chapter_dir_name(*n),
                slugify(title)
            );
        }
        // The second one would silently replace the first.
        if let Some((_, first)) = found[..i].iter().find(|(m, _)| m == n) {
            bail!("several entries are chapter {}: \"{}\" and \"{}\". Rename them or import them one by one with --chapter", chapter_dir_name(*n), first.display(), path.display());
        }
    }
    found.into_iter().map(|(n, path)| Ok((n, import_chapter(&path, title, n)?))).collect()
}

/// Whether the name of a file or folder says which chapter it is.
fn has_number(path: &Path) -> bool {
    let name = if path.is_dir() { path.file_name() } else { path.file_stem() };
    name.is_some_and(|n| guess_chapter(&n.to_string_lossy()).is_some())
}

/// The chapters of a file or folder: their numbers, and the archive or folder of images of each.
fn find_chapters(src: &Path, chapter: Option<f64>) -> Result<Vec<(f64, PathBuf)>> {
    if src.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(src)?.filter_map(|e| e.ok().map(|e| e.path())).collect();
        entries.sort_by_key(|p| natural_key(&p.file_name().unwrap().to_string_lossy()));
        if entries.iter().any(|p| is_image(p)) {
            let n = chapter.or_else(|| src.file_name().and_then(|f| guess_chapter(&f.to_string_lossy()))).unwrap_or(1.0);
            return Ok(vec![(n, src.to_path_buf())]);
        }
        let mut out = Vec::new();
        for (i, entry) in entries.iter().filter(|p| !is_junk(p) && (p.is_dir() || is_archive(p))).enumerate() {
            // A folder has no extension to drop: `Chapter 1.5` is chapter 1.5, not 1.
            let name = if entry.is_dir() { entry.file_name() } else { entry.file_stem() }.unwrap().to_string_lossy();
            let n = guess_chapter(&name).unwrap_or((i + 1) as f64);
            out.extend(find_chapters(entry, Some(n))?);
        }
        if out.is_empty() {
            bail!("no images or archives in {}", src.display());
        }
        return Ok(out);
    }

    let n = chapter.or_else(|| guess_chapter(&src.file_stem().unwrap().to_string_lossy())).unwrap_or(1.0);
    Ok(vec![(n, src.to_path_buf())])
}

fn import_chapter(src: &Path, title: &str, n: f64) -> Result<usize> {
    if src.is_dir() {
        return store_files(title, n, &chapter_pages(src)?);
    }
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "cbz" | "zip" | "epub" => import_zip(src, title, n),
        "pdf" => replace_chapter(&chapter_dir(title, n), |dir| render_pdf(src, dir)),
        "cbr" | "rar" | "cb7" | "7z" => import_with_unarchiver(src, title, n),
        _ if is_image(src) => store_files(title, n, &[src.to_path_buf()]),
        _ => bail!("unsupported format: {} (expected: cbz, zip, epub, pdf, cbr, or a folder of images)", src.display()),
    }
}

/// Hidden entries and macOS resource forks are never chapters.
fn is_junk(p: &Path) -> bool {
    p.file_name().map(|n| n.to_string_lossy()).is_some_and(|n| n.starts_with('.') || n == "__MACOSX")
}

fn is_archive(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("cbz" | "zip" | "epub" | "pdf" | "cbr" | "rar" | "cb7" | "7z")
    )
}

fn chapter_dir(title: &str, n: f64) -> PathBuf {
    title_dir(title).join(chapter_dir_name(n))
}

/// Whether every page of a chapter folder is an image that can be read to its end.
pub fn check_pages(dir: &Path) -> Result<()> {
    for page in chapter_pages(dir)? {
        let name = page.file_name().unwrap().to_string_lossy();
        image::ImageReader::open(&page)?.with_guessed_format()?.decode().with_context(|| format!("page {name} is not a readable image"))?;
    }
    Ok(())
}

/// Fills a new version of the chapter folder `dest` aside, then swaps it in. A chapter that is
/// already there is only replaced by a complete one whose pages all open.
pub fn replace_chapter(dest: &Path, fill: impl FnOnce(&Path) -> Result<usize>) -> Result<usize> {
    let title = dest.parent().context("a chapter folder has a title folder")?;
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    let aside = |state: &str| title.join(format!(".{name}.{state}-{}", std::process::id()));
    let (new, old) = (aside("new"), aside("old"));
    let swap = || -> Result<usize> {
        fs::create_dir_all(&new)?;
        let count = fill(&new)?;
        ensure!(count > 0, "no pages for chapter {name}");
        if dest.exists() {
            check_pages(&new).with_context(|| format!("the chapter {name} already in the library was kept"))?;
            fs::rename(dest, &old)?;
        }
        if let Err(e) = fs::rename(&new, dest) {
            fs::rename(&old, dest).ok();
            return Err(e.into());
        }
        fs::remove_dir_all(&old).ok();
        Ok(count)
    };
    swap().inspect_err(|_| {
        fs::remove_dir_all(&new).ok();
        // Only goes if this chapter was to be its first: a title folder with chapters is not empty.
        fs::remove_dir(title).ok();
    })
}

fn store_files(title: &str, n: f64, images: &[PathBuf]) -> Result<usize> {
    replace_chapter(&chapter_dir(title, n), |dir| {
        for (i, img) in images.iter().enumerate() {
            let ext = img.extension().unwrap().to_string_lossy().to_ascii_lowercase();
            fs::copy(img, dir.join(format!("{:03}.{ext}", i + 1)))?;
        }
        Ok(images.len())
    })
}

/// Pages of an EPUB in reading order: OPF spine → img tags in the XHTML files.
fn epub_image_order(archive: &mut zip::ZipArchive<fs::File>) -> Option<Vec<String>> {
    let container = read_entry(archive, "META-INF/container.xml")?;
    let opf_path = attr_after(&container, "full-path=")?;
    let opf = read_entry(archive, &opf_path)?;
    let base = Path::new(&opf_path).parent().unwrap_or(Path::new(""));

    let mut manifest = std::collections::HashMap::new();
    for item in opf.split("<item ").skip(1) {
        if let (Some(id), Some(href)) = (attr_after(item, "id="), attr_after(item, "href=")) {
            manifest.insert(id, href);
        }
    }
    let mut images = Vec::new();
    for itemref in opf.split("<itemref ").skip(1) {
        let href = manifest.get(&attr_after(itemref, "idref=")?)?;
        let doc_path = find_entry(archive, base, href);
        let doc = read_entry(archive, &doc_path)?;
        let doc_base = Path::new(&doc_path).parent().unwrap_or(Path::new("")).to_path_buf();
        for tag in doc.split("<img").skip(1).chain(doc.split("<image").skip(1)) {
            if let Some(src) = attr_after(tag, "src=").or_else(|| attr_after(tag, "xlink:href=")).or_else(|| attr_after(tag, "href=")) {
                images.push(find_entry(archive, &doc_base, &src));
            }
        }
    }
    (!images.is_empty()).then_some(images)
}

fn read_entry(archive: &mut zip::ZipArchive<fs::File>, name: &str) -> Option<String> {
    let mut s = String::new();
    archive.by_name(name).ok()?.read_to_string(&mut s).ok()?;
    Some(s)
}

fn attr_after(s: &str, key: &str) -> Option<String> {
    let rest = &s[s.find(key)? + key.len()..];
    let quote = rest.chars().next()?;
    let rest = &rest[1..];
    Some(rest[..rest.find(quote)?].to_string())
}

fn join_zip_path(base: &Path, href: &str) -> String {
    let mut parts: Vec<String> = base.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    for seg in href.split('#').next().unwrap_or("").split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s.to_string()),
        }
    }
    parts.join("/")
}

/// The archive entry a link of an EPUB points to. Links are URLs inside XML: `page 1&2.jpg` is
/// written `page%201&amp;2.jpg`. Some archives name their entries that way too, so as is first.
fn find_entry(archive: &mut zip::ZipArchive<fs::File>, base: &Path, href: &str) -> String {
    let raw = join_zip_path(base, href);
    if archive.by_name(&raw).is_ok() { raw } else { percent_decode(&join_zip_path(base, &unescape_xml(href))) }
}

/// Replaces the character references of XML: `&amp;`, `&#38;` and `&#x26;` are all `&`.
fn unescape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let reference = rest.find(';').map(|end| &rest[1..end]);
        let found = reference.and_then(|name| match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => {
                let number = name.strip_prefix('#')?;
                let code = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16),
                    None => number.parse(),
                };
                code.ok().and_then(char::from_u32)
            }
        });
        // An `&` on its own stays as it is.
        out.push(found.unwrap_or('&'));
        rest = &rest[if found.is_some() { reference.unwrap_or_default().len() + 2 } else { 1 }..];
    }
    out + rest
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn import_zip(src: &Path, title: &str, n: f64) -> Result<usize> {
    let mut archive = zip::ZipArchive::new(fs::File::open(src)?).with_context(|| format!("unreadable archive: {}", src.display()))?;
    let mut names: Vec<String> = (0..archive.len())
        .filter_map(|i| archive.by_index(i).ok().and_then(|f| f.name().ok().map(|n| n.to_string())))
        .filter(|n| is_image(Path::new(n)) && !n.starts_with("__MACOSX"))
        .collect();
    let is_epub = src.extension().is_some_and(|e| e.eq_ignore_ascii_case("epub"));
    names.sort_by_key(|n| natural_key(n));
    if let Some(order) = is_epub.then(|| epub_image_order(&mut archive)).flatten() {
        let mut order: Vec<String> = order.into_iter().filter(|n| names.contains(n)).collect();
        order.dedup();
        // Pages whose links lead nowhere are still pages.
        if !order.is_empty() {
            names = order;
        }
    }
    if names.is_empty() {
        bail!("no images in {}", src.display());
    }
    replace_chapter(&chapter_dir(title, n), |dir| {
        for (i, name) in names.iter().enumerate() {
            let ext = Path::new(name).extension().unwrap().to_string_lossy().to_ascii_lowercase();
            let mut buf = Vec::new();
            archive.by_name(name)?.read_to_end(&mut buf).with_context(|| format!("{name} is damaged in {}", src.display()))?;
            fs::write(dir.join(format!("{:03}.{ext}", i + 1)), buf)?;
        }
        Ok(names.len())
    })
}

fn render_pdf(src: &Path, dir: &Path) -> Result<usize> {
    let status = Command::new("pdftoppm")
        .args(["-r", "150", "-png"])
        .arg(src)
        .arg(dir.join("p"))
        .status()
        .context("pdftoppm not found (brew install poppler)")?;
    if !status.success() {
        bail!("pdftoppm failed on {}", src.display());
    }
    renumber(dir)
}

fn import_with_unarchiver(src: &Path, title: &str, n: f64) -> Result<usize> {
    let tmp = tempdir_in_library()?;
    let ok = Command::new("unar").args(["-q", "-o"]).arg(&tmp).arg(src).status().map(|s| s.success()).unwrap_or(false)
        || Command::new("7z").arg("x").arg(format!("-o{}", tmp.display())).arg(src).status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        fs::remove_dir_all(&tmp).ok();
        bail!("cannot extract {}: install `unar` or `7z` (brew install unar)", src.display());
    }
    let mut images: Vec<PathBuf> = walkdir::WalkDir::new(&tmp)
        .into_iter()
        .filter_map(|e| e.ok())
        .map(|e| e.into_path())
        .filter(|p| is_image(p))
        .collect();
    images.sort_by_key(|p| natural_key(&p.to_string_lossy()));
    let count = if images.is_empty() { Err(anyhow::anyhow!("no images in {}", src.display())) } else { store_files(title, n, &images) };
    fs::remove_dir_all(&tmp).ok();
    count
}

fn tempdir_in_library() -> Result<PathBuf> {
    let dir = library_dir().join(format!(".tmp-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Renames a folder's images to `001.ext`, `002.ext`… in natural order.
fn renumber(dir: &Path) -> Result<usize> {
    let pages = chapter_pages(dir)?;
    let staged: Vec<PathBuf> = pages
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let tmp = dir.join(format!(".{i}.tmp"));
            fs::rename(p, &tmp).map(|_| tmp)
        })
        .collect::<std::io::Result<_>>()?;
    for (i, (tmp, orig)) in staged.iter().zip(&pages).enumerate() {
        let ext = orig.extension().unwrap().to_string_lossy().to_ascii_lowercase();
        fs::rename(tmp, dir.join(format!("{:03}.{ext}", i + 1)))?;
    }
    Ok(pages.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_guess() {
        assert_eq!(guess_chapter("Vinland Saga - Ch. 101"), Some(101.0));
        assert_eq!(guess_chapter("vinland_saga_c101.5"), Some(101.5));
        assert_eq!(guess_chapter("Vinland Saga Tome 12"), Some(12.0));
        assert_eq!(guess_chapter("Chapitre 7 - Le retour"), Some(7.0));
        assert_eq!(guess_chapter("no number"), None);
    }

    #[test]
    fn chapter_markers_start_a_word() {
        assert_eq!(guess_chapter("Naruto_c700_v2_Scans"), Some(700.0));
        assert_eq!(guess_chapter("Arc 5 - 12"), Some(12.0));
        assert_eq!(guess_chapter("Chapter 5 - The Chapter of Doom"), Some(5.0));
    }

    #[test]
    fn default_title_keeps_dots_in_folder_names() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Dr. Stone");
        fs::create_dir(&folder).unwrap();
        assert_eq!(default_title(&folder), "Dr. Stone");
        let file = dir.path().join("One Piece.v2.cbz");
        fs::write(&file, b"").unwrap();
        assert_eq!(default_title(&file), "One Piece.v2");
        assert_eq!(default_title(&folder.join("..")), dir.path().canonicalize().unwrap().file_name().unwrap().to_string_lossy());
    }

    #[test]
    fn chapter_names() {
        assert_eq!(chapter_dir_name(101.0), "101");
        assert_eq!(chapter_dir_name(101.5), "101.5");
    }

    #[test]
    fn zip_paths() {
        assert_eq!(join_zip_path(Path::new("OEBPS/text"), "../images/p1.jpg"), "OEBPS/images/p1.jpg");
        assert_eq!(percent_decode("a%20b/%C3%A9.jpg"), "a b/é.jpg");
        assert_eq!(percent_decode("100%.jpg"), "100%.jpg");
        assert_eq!(percent_decode("%é%4"), "%é%4");
        assert_eq!(attr_after(r#"<rootfile full-path="OEBPS/content.opf" />"#, "full-path="), Some("OEBPS/content.opf".into()));
    }
}
