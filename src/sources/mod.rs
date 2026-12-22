//! Online sources. Each one returns series and chapters, then downloads a
//! chapter into the local library.

pub mod mangadex;

use std::path::Path;

use anyhow::{Result, bail};

use crate::library;

#[derive(Debug, Clone)]
pub struct SeriesHit {
    pub id: String,
    pub title: String,
    pub year: Option<i64>,
    pub status: String,
    pub languages: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ChapterInfo {
    pub id: String,
    pub chapter: Option<f64>,
    pub volume: Option<String>,
    pub title: String,
    pub pages: u32,
    pub group: String,
    /// Chapter published elsewhere (official publisher): no downloadable pages.
    pub external_url: Option<String>,
}

pub trait Source {
    fn search(&self, query: &str, lang: Option<&str>) -> Result<Vec<SeriesHit>>;
    fn chapters(&self, series_id: &str, lang: &str) -> Result<Vec<ChapterInfo>>;
    fn series_title(&self, series_id: &str) -> Result<String>;
    /// Downloads the pages into `dest` (created empty). Returns the number of pages.
    fn fetch(&self, chapter: &ChapterInfo, dest: &Path) -> Result<usize>;
}

pub fn by_name(name: &str) -> Result<Box<dyn Source>> {
    match name {
        "mangadex" => Ok(Box::new(mangadex::MangaDex::new()?)),
        other => bail!("unknown source: {other} (available: mangadex)"),
    }
}

/// Downloads chapters into the folder of a title. Each one is complete or absent, and one already
/// there survives a failure. Fails if a download did, after trying them all.
pub fn download(source: &dyn Source, title_dir: &Path, chapters: &[&ChapterInfo]) -> Result<()> {
    let (mut fetched, mut failed) = (0, 0);
    for c in chapters {
        let Some(n) = c.chapter else { continue };
        let name = library::chapter_dir_name(n);
        // Known before asking: such a chapter among many is not a failure of the run.
        if c.external_url.is_some() || c.pages == 0 {
            let why = c.external_url.as_ref().map_or("it has no pages there".into(), |url| format!("it is hosted by the publisher ({url})"));
            eprintln!("ch {name} skipped: {why}, nothing to download");
            continue;
        }
        let pages = library::replace_chapter(&title_dir.join(&name), |dir| {
            let pages = source.fetch(c, dir)?;
            library::check_pages(dir)?;
            Ok(pages)
        });
        match pages {
            Ok(pages) => {
                fetched += 1;
                println!("ch {name}: {pages} pages ({})", c.group);
            }
            Err(e) => {
                failed += 1;
                eprintln!("ch {name} failed: {e:#}");
            }
        }
    }
    println!("{fetched}/{} chapters in {}", chapters.len(), title_dir.display());
    if failed > 0 {
        bail!("{failed} chapters could not be downloaded; what the library already had was kept. Run the same command again");
    }
    if fetched == 0 {
        bail!("nothing was downloaded");
    }
    Ok(())
}

/// `101-110`, `1,3,5-7`, `all`.
pub fn parse_chapter_spec(spec: &str) -> Result<Vec<(f64, f64)>> {
    if spec == "all" {
        return Ok(vec![(f64::MIN, f64::MAX)]);
    }
    spec.split(',')
        .map(|part| {
            let part = part.trim();
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
                (Ok(a), Ok(b)) if a <= b => Ok((a, b)),
                _ => bail!("invalid chapter range: {part}"),
            }
        })
        .collect()
}

pub fn in_spec(spec: &[(f64, f64)], n: f64) -> bool {
    spec.iter().any(|&(a, b)| n >= a && n <= b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chapter 1 downloads, chapter 2 stops after a page, chapter 3 gets an error page for an image.
    struct Stub;

    impl Source for Stub {
        fn search(&self, _: &str, _: Option<&str>) -> Result<Vec<SeriesHit>> {
            unreachable!()
        }
        fn chapters(&self, _: &str, _: &str) -> Result<Vec<ChapterInfo>> {
            unreachable!()
        }
        fn series_title(&self, _: &str) -> Result<String> {
            unreachable!()
        }
        fn fetch(&self, chapter: &ChapterInfo, dest: &Path) -> Result<usize> {
            image::RgbImage::new(4, 4).save(dest.join("001.png"))?;
            match chapter.chapter {
                Some(2.0) => bail!("page 2 not found"),
                Some(3.0) => std::fs::write(dest.join("002.png"), "<html>busy</html>")?,
                _ => {}
            }
            Ok(1)
        }
    }

    fn info(n: f64, external: bool) -> ChapterInfo {
        let external_url = external.then(|| "https://publisher.example".to_string());
        ChapterInfo { id: "x".into(), chapter: Some(n), volume: None, title: String::new(), pages: u32::from(!external), group: String::new(), external_url }
    }

    /// A title folder where these chapters hold one file, `mine.png`.
    fn library_with(chapters: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for ch in chapters {
            std::fs::create_dir(dir.path().join(ch)).unwrap();
            std::fs::write(dir.path().join(ch).join("mine.png"), "mine").unwrap();
        }
        dir
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = walkdir::WalkDir::new(dir)
            .into_iter()
            .map(|e| e.unwrap())
            .filter(|e| e.file_type().is_file())
            .map(|e| e.path().strip_prefix(dir).unwrap().to_string_lossy().into())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_failed_download_keeps_the_chapter_and_fails_the_run() {
        for n in [2.0, 3.0] {
            let dir = library_with(&["1", "2", "3"]);
            let err = download(&Stub, dir.path(), &[&info(n, false), &info(1.0, false)]).unwrap_err().to_string();
            assert!(err.contains("1 chapters could not be downloaded"), "{err}");
            assert_eq!(files(dir.path()), ["1/001.png", "2/mine.png", "3/mine.png"], "chapter {n}");
        }
        let empty = library_with(&[]);
        let title = empty.path().join("new");
        download(&Stub, &title, &[&info(2.0, false)]).unwrap_err();
        assert!(!title.exists(), "a title with no chapter was left behind");
    }

    #[test]
    fn a_publisher_chapter_is_skipped_and_leaves_the_library_alone() {
        let dir = library_with(&["4"]);
        download(&Stub, dir.path(), &[&info(1.0, false), &info(4.0, true)]).unwrap();
        assert_eq!(files(dir.path()), ["1/001.png", "4/mine.png"]);
        assert!(download(&Stub, dir.path(), &[&info(4.0, true)]).is_err(), "nothing downloaded is not a success");
    }

    #[test]
    fn chapter_spec() {
        let s = parse_chapter_spec("1,3,5-7").unwrap();
        assert!(in_spec(&s, 1.0) && in_spec(&s, 6.0) && in_spec(&s, 7.0));
        assert!(!in_spec(&s, 2.0) && !in_spec(&s, 8.0));
        assert!(parse_chapter_spec("9-3").is_err());
        assert!(in_spec(&parse_chapter_spec("all").unwrap(), 101.5));
    }
}
