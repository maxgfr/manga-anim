//! Project = a page range from a library title, plus everything derived from it
//! (analysis, voices, timeline, videos) in `projects/<name>/`.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::home::{copy_tree, projects_dir, slugify, write_atomic};
use crate::library;

/// Reading direction: `rtl` for Japanese manga, `ltr` for comics and webtoons.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Rtl,
    Ltr,
}

/// Position in a title: `ch101:p3`. `ch101` alone means the whole chapter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PagePos {
    pub chapter: f64,
    pub page: Option<usize>,
}

impl std::str::FromStr for PagePos {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim().to_lowercase();
        let (ch, page) = match s.split_once(':') {
            Some((c, p)) => (c, Some(p)),
            None => (s.as_str(), None),
        };
        let chapter = ch
            .trim_start_matches("ch")
            .trim_start_matches('c')
            .parse::<f64>()
            .with_context(|| format!("invalid position \"{s}\" (expected ch101 or ch101:p3)"))?;
        let page = page
            .map(|p| p.trim_start_matches('p').parse::<usize>().with_context(|| format!("invalid page in \"{s}\"")))
            .transpose()?;
        if page == Some(0) {
            bail!("pages start at 1");
        }
        Ok(Self { chapter, page })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageRef {
    /// Name in `pages/`: `0001.png`.
    pub file: String,
    pub chapter: f64,
    pub page: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub name: String,
    pub title: String,
    /// ISO 639-1 language code of the text on the pages (`fr`, `en`, `ja`…).
    pub lang: String,
    pub direction: Direction,
    pub from: String,
    pub to: String,
    pub pages: Vec<PageRef>,
}

pub struct Project {
    pub root: PathBuf,
    pub cfg: ProjectConfig,
}

impl Project {
    pub fn dir(name: &str) -> PathBuf {
        projects_dir().join(slugify(name))
    }

    pub fn open(name: &str) -> Result<Self> {
        let root = Self::dir(name);
        let path = root.join("project.toml");
        if !path.exists() && root.join("story.json").exists() {
            bail!("the spin-off {0} is not built yet: manga story build {0}", slugify(name));
        }
        let text = fs::read_to_string(&path).with_context(|| format!("project not found: {} (manga project new …)", root.display()))?;
        let cfg = toml::from_str(&text).with_context(|| format!("invalid project: {}", path.display()))?;
        Ok(Self { cfg, root })
    }

    pub fn save(&self) -> Result<()> {
        write_atomic(&self.root.join("project.toml"), toml::to_string_pretty(&self.cfg)?)?;
        Ok(())
    }

    /// Copies a file or folder of the project about to be replaced to `previous/<name>-<n>`, and
    /// says where: it may hold hours of corrections. Nothing to keep is not an error.
    pub fn keep_previous(&self, rel: &str) -> Result<()> {
        let source = self.path(rel);
        if !source.exists() {
            return Ok(());
        }
        let (name, extension) = rel.rsplit_once('.').map_or((rel, String::new()), |(n, e)| (n, format!(".{e}")));
        let dest = (1..).map(|i| self.path(format!("previous/{name}-{i}{extension}"))).find(|p| !p.exists()).unwrap();
        fs::create_dir_all(self.path("previous"))?;
        let copied = if source.is_dir() { copy_tree(&source, &dest) } else { fs::copy(&source, &dest).map(|_| ()) };
        copied.with_context(|| format!("{rel} was not replaced: it could not be copied to {} first", dest.display()))?;
        println!("the {rel} being replaced is kept in {}", dest.display());
        Ok(())
    }

    pub fn path(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.root.join(rel)
    }

    pub fn page_path(&self, page: &PageRef) -> PathBuf {
        self.root.join("pages").join(&page.file)
    }

    pub fn analysis_path(&self, page: &PageRef) -> PathBuf {
        self.root.join("analysis").join(format!("{}.json", stem(&page.file)))
    }

    /// Creates the project by copying the pages in the range `from..=to`.
    pub fn create(name: &str, title: &str, from: PagePos, to: PagePos, lang: &str, direction: Direction) -> Result<Self> {
        ensure!(!slugify(name).is_empty(), "\"{name}\" has no letter or digit to name a project folder");
        let root = Self::dir(name);
        // The analysis, voices and edit of the old range would silently apply to the new pages.
        ensure!(!root.join("project.toml").exists(), "project {} already exists: pick another name, or delete {} first", slugify(name), root.display());
        ensure!(!root.join("story.json").exists(), "{} is a spin-off: pick another name, or build it with manga story build {0}", slugify(name));
        let title = slugify(title);
        let chapters = library::chapters(&title)?;
        let mut selected = Vec::new();
        for (n, dir) in &chapters {
            if *n < from.chapter || *n > to.chapter {
                continue;
            }
            let pages = library::chapter_pages(dir)?;
            for (i, path) in pages.iter().enumerate() {
                let p = i + 1;
                if *n == from.chapter && from.page.is_some_and(|f| p < f) {
                    continue;
                }
                if *n == to.chapter && to.page.is_some_and(|t| p > t) {
                    continue;
                }
                selected.push((*n, p, path.clone()));
            }
        }
        if selected.is_empty() {
            let have: Vec<String> = chapters.iter().map(|(n, _)| library::chapter_dir_name(*n)).collect();
            bail!("no pages in this range. Chapters available for {title}: {}", have.join(", "));
        }

        let pages_dir = root.join("pages");
        if pages_dir.exists() {
            fs::remove_dir_all(&pages_dir)?;
        }
        fs::create_dir_all(&pages_dir)?;
        let mut pages = Vec::new();
        for (i, (chapter, page, src)) in selected.into_iter().enumerate() {
            let ext = src.extension().unwrap().to_string_lossy().to_ascii_lowercase();
            let file = format!("{:04}.{ext}", i + 1);
            fs::copy(&src, pages_dir.join(&file))?;
            pages.push(PageRef { file, chapter, page });
        }
        let fmt = |p: PagePos| match p.page {
            Some(pg) => format!("ch{}:p{pg}", library::chapter_dir_name(p.chapter)),
            None => format!("ch{}", library::chapter_dir_name(p.chapter)),
        };
        let project = Self {
            cfg: ProjectConfig {
                name: slugify(name),
                title,
                lang: lang.to_string(),
                direction,
                from: fmt(from),
                to: fmt(to),
                pages,
            },
            root,
        };
        project.save()?;
        if !project.path("cast.toml").exists() {
            fs::write(project.path("cast.toml"), crate::voice::default_cast(lang))?;
        }
        Ok(project)
    }
}

pub fn stem(file: &str) -> &str {
    file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_pos() {
        let p: PagePos = "ch101:p3".parse().unwrap();
        assert_eq!(p, PagePos { chapter: 101.0, page: Some(3) });
        let p: PagePos = "CH101.5".parse().unwrap();
        assert_eq!(p, PagePos { chapter: 101.5, page: None });
        let p: PagePos = "12:4".parse().unwrap();
        assert_eq!(p, PagePos { chapter: 12.0, page: Some(4) });
        assert!("ch1:p0".parse::<PagePos>().is_err());
        assert!("page".parse::<PagePos>().is_err());
    }
}
