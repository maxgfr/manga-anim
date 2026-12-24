//! Command-level regressions: real binary, throwaway MANGA_HOME, no worker and no model.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

struct Env {
    dir: TempDir,
    home: PathBuf,
    /// Put first on PATH: fake external tools.
    bin: PathBuf,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        Self { dir, home, bin }
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> Output {
        let path = format!("{}:{}", self.bin.display(), std::env::var("PATH").unwrap());
        Command::new(env!("CARGO_BIN_EXE_manga")).args(args).current_dir(cwd).env("MANGA_HOME", &self.home).env("PATH", path).env("OPENROUTER_API_KEY", "test-key-not-real").output().unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in(self.dir.path(), args)
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "manga {args:?} failed: {}", text(&out));
        text(&out)
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert_eq!(out.status.code(), Some(1), "manga {args:?} should fail cleanly: {}", text(&out));
        text(&out)
    }

    fn fake_tool(&self, name: &str, script: &str) {
        let path = self.bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Stands in for the workers: draws every image asked for and answers `bill` when asked what
    /// the clips cost. The tasks that ran are in `tasks()`.
    fn fake_workers(&self, bill: &str) {
        let dir = self.dir.path().display();
        image::RgbImage::new(32, 18).save(self.dir.path().join("drawn.png")).unwrap();
        fs::write(self.dir.path().join("bill.json"), bill).unwrap();
        let field = |name: &str| format!(r#"grep -o '"{name}": "[^"]*"' "$job" | cut -d'"' -f4"#);
        self.fake_tool(
            "uv",
            &format!(
                "for job; do :; done\necho \"$7\" >> '{dir}/tasks'\n{} | while read -r out; do mkdir -p \"$(dirname \"$out\")\"; cp '{dir}/drawn.png' \"$out\"; done\n\
                 {} | while read -r out; do cp '{dir}/bill.json' \"$out\"; done",
                field("out"),
                field("check")
            ),
        );
    }

    fn tasks(&self) -> String {
        fs::read_to_string(self.dir.path().join("tasks")).unwrap_or_default()
    }

    /// A folder of `n` valid one-chapter pages, under the test directory.
    fn pages(&self, rel: &str, n: usize) -> PathBuf {
        let dir = self.dir.path().join(rel);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..n {
            image::RgbImage::new(16, 24).save(dir.join(format!("{i}.png"))).unwrap();
        }
        dir
    }

    fn library(&self, rel: &str) -> PathBuf {
        self.home.join("library").join(rel)
    }

    fn project(&self, rel: &str) -> PathBuf {
        self.home.join("projects").join(rel)
    }

    /// Library title `t` with chapter 1 of two pages, and a project over it.
    fn with_project(&self, name: &str) {
        let src = self.pages("src-pages", 2);
        self.ok(&["import", src.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
        self.ok(&["project", "new", name, "--title", "t", "--from", "ch1", "--to", "ch1", "--lang", "en"]);
    }
}

/// Every file and folder under `dir`, with the size of the files.
fn snapshot(dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut v: Vec<(PathBuf, u64)> = walkdir::WalkDir::new(dir).into_iter().map(|e| e.unwrap()).map(|e| (e.path().to_path_buf(), if e.file_type().is_file() { e.metadata().unwrap().len() } else { 0 })).collect();
    v.sort();
    v
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    v.sort();
    v
}

#[test]
fn import_of_the_current_folder_uses_its_name() {
    let env = Env::new();
    let dir = env.pages("My Book ch3", 1);
    let out = env.run_in(&dir, &["import", "."]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(names(&env.library("my-book-ch3/3")), ["001.png"]);
}

#[test]
fn folder_title_keeps_its_dots() {
    let env = Env::new();
    let dir = env.pages("Dr. Stone", 1);
    env.ok(&["import", dir.to_str().unwrap()]);
    assert!(env.library("dr-stone").is_dir());
}

#[test]
fn series_folders_keep_decimal_chapters() {
    let env = Env::new();
    for ch in ["series/Chapter 1", "series/Chapter 1.5"] {
        env.pages(ch, 1);
    }
    let series = env.dir.path().join("series");
    env.ok(&["import", series.to_str().unwrap(), "--title", "s"]);
    assert_eq!(names(&env.library("s")), ["1", "1.5"]);
}

#[test]
fn series_folder_ignores_macos_junk() {
    let env = Env::new();
    env.pages("series/ch 1", 1);
    let junk = env.dir.path().join("series/__MACOSX");
    fs::create_dir_all(&junk).unwrap();
    fs::write(junk.join("._x"), b"x").unwrap();
    let series = env.dir.path().join("series");
    env.ok(&["import", series.to_str().unwrap(), "--title", "s"]);
    assert_eq!(names(&env.library("s")), ["1"]);
}

#[test]
fn series_entries_with_the_same_chapter_are_refused() {
    let env = Env::new();
    env.pages("series/Vol 1 Ch 1", 1);
    env.pages("series/Vol 2 Ch 1", 2);
    let series = env.dir.path().join("series");
    let err = env.fails(&["import", series.to_str().unwrap(), "--title", "s"]);
    assert!(err.contains("several entries are chapter 1"), "{err}");
    assert!(!env.library("s").exists(), "written before the conflict was seen");
}

#[test]
fn nested_series_with_the_same_chapter_are_refused() {
    let env = Env::new();
    env.pages("series/Vol 1/Ch 1", 1);
    env.pages("series/Vol 2/Ch 1", 2);
    let series = env.dir.path().join("series");
    let err = env.fails(&["import", series.to_str().unwrap(), "--title", "s"]);
    assert!(err.contains("several entries are chapter 1") && err.contains("Vol 1/Ch 1") && err.contains("Vol 2/Ch 1"), "{err}");
    assert!(!env.library("s").exists(), "written before the conflict was seen");
    fs::rename(series.join("Vol 2/Ch 1"), series.join("Vol 2/Ch 2")).unwrap();
    env.ok(&["import", series.to_str().unwrap(), "--title", "s"]);
    assert_eq!(names(&env.library("s")), ["1", "2"]);
    assert_eq!(names(&env.library("s/2")), ["001.png", "002.png"]);
}

#[test]
fn a_chapter_is_only_replaced_by_one_that_opens() {
    let env = Env::new();
    let good = env.pages("good", 3);
    env.ok(&["import", good.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    let bad = env.pages("bad", 2);
    // A page cut short: its header still reads well.
    let page = fs::read(bad.join("1.png")).unwrap();
    fs::write(bad.join("1.png"), &page[..page.len() - 30]).unwrap();
    let err = env.fails(&["import", bad.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    assert!(err.contains("was kept") && err.contains("002.png"), "{err}");
    assert_eq!(names(&env.library("t")), ["1"]);
    assert_eq!(names(&env.library("t/1")).len(), 3);
    let better = env.pages("better", 1);
    env.ok(&["import", better.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    assert_eq!(names(&env.library("t")), ["1"]);
    assert_eq!(names(&env.library("t/1")), ["001.png"]);
}

#[test]
fn a_book_without_a_number_does_not_replace_another() {
    let env = Env::new();
    let first = env.pages("Prologue", 3);
    env.ok(&["import", first.to_str().unwrap(), "--title", "t"]);
    let second = env.pages("Epilogue", 1);
    let err = env.fails(&["import", second.to_str().unwrap(), "--title", "t"]);
    assert!(err.contains("Epilogue") && err.contains("--chapter"), "{err}");
    assert_eq!(names(&env.library("t/1")).len(), 3);
    env.ok(&["import", second.to_str().unwrap(), "--title", "t", "--chapter", "2"]);
    assert_eq!(names(&env.library("t")), ["1", "2"]);
}

/// An EPUB of one page per entry of `images`: (name in the archive, link written in the page).
fn epub(path: &Path, images: &[(&str, &str)]) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let mut add = |name: &str, body: &[u8]| {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(body).unwrap();
    };
    let mut manifest = String::new();
    let mut spine = String::new();
    for (i, (name, link)) in images.iter().enumerate() {
        let mut png = std::io::Cursor::new(Vec::new());
        // Each page has its own width, to recognize it once renamed.
        image::RgbImage::new(10 + i as u32, 8).write_to(&mut png, image::ImageFormat::Png).unwrap();
        add(&format!("OEBPS/{name}"), png.get_ref());
        add(&format!("OEBPS/text {i}.xhtml"), format!(r#"<html><body><img src="{link}"/></body></html>"#).as_bytes());
        manifest += &format!(r#"<item id="p{i}" href="text%20{i}.xhtml"/>"#);
        spine += &format!(r#"<itemref idref="p{i}"/>"#);
    }
    add("META-INF/container.xml", br#"<container><rootfile full-path="OEBPS/content.opf"/></container>"#);
    add("OEBPS/content.opf", format!("<package><manifest>{manifest}</manifest><spine>{spine}</spine></package>").as_bytes());
    zip.finish().unwrap();
}

#[test]
fn epub_pages_with_spaces_and_accents_are_all_imported_in_order() {
    let env = Env::new();
    let book = env.dir.path().join("book.epub");
    // By name alone, the last page would come first.
    epub(&book, &[("img/z page.png", "img/z%20page.png"), ("img/b&c.png", "img/b&amp;c.png"), ("img/a é.png", "img/a%20%C3%A9.png")]);
    env.ok(&["import", book.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    let widths: Vec<u32> = names(&env.library("t/1")).iter().map(|n| image::image_dimensions(env.library("t/1").join(n)).unwrap().0).collect();
    assert_eq!(widths, [10, 11, 12]);
}

#[test]
fn epub_links_with_any_xml_reference_are_followed() {
    let env = Env::new();
    let book = env.dir.path().join("book.epub");
    epub(&book, &[("c.png", "c.png"), ("b's.png", "b&#x27;s.png"), ("a&b.png", "a&#38;b.png"), ("0 \"q\".png", "0%20&quot;q&quot;.png")]);
    env.ok(&["import", book.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    let widths: Vec<u32> = names(&env.library("t/1")).iter().map(|n| image::image_dimensions(env.library("t/1").join(n)).unwrap().0).collect();
    assert_eq!(widths, [10, 11, 12, 13]);
}

#[test]
fn analyze_names_an_unreadable_page_before_starting() {
    let env = Env::new();
    let dir = env.pages("pages", 2);
    fs::write(dir.join("1.png"), b"not a png").unwrap();
    env.ok(&["import", dir.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    env.ok(&["project", "new", "p", "--title", "t", "--from", "ch1", "--to", "ch1", "--lang", "en"]);
    let err = env.fails(&["analyze", "p", "--detector", "vision"]);
    assert!(err.contains("unreadable page") && err.contains("0002.png"), "{err}");
    assert!(!env.project("p/analysis").exists());
}

#[test]
fn chapter_flag_is_refused_on_a_series() {
    let env = Env::new();
    env.pages("series/ch 1", 1);
    let series = env.dir.path().join("series");
    let err = env.fails(&["import", series.to_str().unwrap(), "--title", "s", "--chapter", "9"]);
    assert!(err.contains("--chapter"), "{err}");
    assert!(!env.library("s").exists());
}

#[test]
fn title_without_letters_is_refused() {
    let env = Env::new();
    let dir = env.pages("pages", 1);
    env.fails(&["import", dir.to_str().unwrap(), "--title", "???", "--chapter", "1"]);
    assert!(!env.library("1").exists(), "chapter written at the library root");
}

#[test]
fn a_fetched_title_without_letters_is_refused() {
    let env = Env::new();
    fs::create_dir_all(env.library("86/1")).unwrap();
    // The chapter would take the place of the whole title "86". No network: the proxy is closed.
    let out = Command::new(env!("CARGO_BIN_EXE_manga"))
        .args(["source", "fetch", "id", "--chapters", "86", "--lang", "en", "--title", "!!!"])
        .envs([("MANGA_HOME", env.home.as_path()), ("HTTPS_PROXY", Path::new("http://127.0.0.1:9"))])
        .output()
        .unwrap();
    assert!(!out.status.success() && text(&out).contains("no letter or digit"), "{}", text(&out));
    assert_eq!(names(&env.library("86")), ["1"]);
}

#[test]
fn missing_input_is_named_in_the_error() {
    let env = Env::new();
    let err = env.fails(&["import", "nowhere.cbz", "--title", "x"]);
    assert!(err.contains("nowhere.cbz"), "{err}");
}

#[test]
fn failed_pdf_keeps_the_existing_chapter() {
    let env = Env::new();
    let dir = env.pages("pages", 2);
    env.ok(&["import", dir.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    env.fake_tool("pdftoppm", "exit 1");
    let pdf = env.dir.path().join("bad.pdf");
    fs::write(&pdf, b"nope").unwrap();
    env.fails(&["import", pdf.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    assert_eq!(names(&env.library("t/1")), ["001.png", "002.png"]);
    env.fails(&["import", pdf.to_str().unwrap(), "--title", "new", "--chapter", "1"]);
    assert!(!env.library("new/1").exists(), "empty chapter left behind");
}

#[test]
fn archive_without_images_creates_no_chapter() {
    let env = Env::new();
    env.fake_tool("unar", "exit 0");
    let archive = env.dir.path().join("empty.7z");
    fs::write(&archive, b"x").unwrap();
    let err = env.fails(&["import", archive.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    assert!(err.contains("no images"), "{err}");
    assert!(!env.library("t/1").exists());
}

#[test]
fn existing_project_is_not_overwritten() {
    let env = Env::new();
    env.with_project("p");
    fs::write(env.project("p/marker"), b"x").unwrap();
    let err = env.fails(&["project", "new", "p", "--title", "t", "--from", "ch1:p2", "--to", "ch1:p2", "--lang", "en"]);
    assert!(err.contains("already exists"), "{err}");
    assert_eq!(names(&env.project("p/pages")).len(), 2);
}

#[test]
fn project_name_without_letters_is_refused() {
    let env = Env::new();
    let dir = env.pages("pages", 1);
    env.ok(&["import", dir.to_str().unwrap(), "--title", "t", "--chapter", "1"]);
    env.fails(&["project", "new", "???", "--title", "t", "--from", "ch1", "--to", "ch1", "--lang", "en"]);
    assert!(!env.home.join("projects/project.toml").exists(), "project written at the projects root");
}

#[test]
fn animate_without_shots_changes_nothing() {
    let env = Env::new();
    env.with_project("p");
    let timeline = r#"{"width":1920,"height":1080,"fps":30,"shots":[
        {"id":"p0001_k0","page":"0001.png","bbox":[0,0,16,24],"duration":2.0,"motion":"static","mode":"motion","lines":[]}]}"#;
    fs::write(env.project("p/timeline.json"), timeline).unwrap();
    let err = env.fails(&["animate", "p"]);
    assert!(err.contains("at least one shot"), "{err}");
    assert_eq!(fs::read_to_string(env.project("p/timeline.json")).unwrap(), timeline);
}

const ANIME_TIMELINE: &str = r#"{"width":1920,"height":1080,"fps":30,"shots":[
    {"id":"p0001_page","page":"0001.png","bbox":[0,0,16,24],"duration":1.5,"motion":"static","mode":"motion","lines":[]},
    {"id":"p0001_k0","page":"0001.png","bbox":[0,0,16,12],"duration":2.2,"motion":"zoom_in","mode":"motion","lines":[]},
    {"id":"p0001_k1","page":"0001.png","bbox":[0,12,16,24],"duration":3.0,"motion":"zoom_out","mode":"animate","lines":[]}]}"#;

fn anime_project() -> Env {
    let env = Env::new();
    env.with_project("p");
    fs::write(env.project("p/timeline.json"), ANIME_TIMELINE).unwrap();
    env
}

const ANIME_API: [&str; 7] = ["--backend", "openrouter", "--image-model", "i/m", "--video-model", "v/m", "--dry-run"];

fn anime_args<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["anime", "p"];
    args.extend(ANIME_API);
    args.extend(extra);
    args
}

#[test]
fn anime_dry_run_counts_without_a_key_or_a_model() {
    let env = anime_project();
    let out = env.ok(&anime_args(&[]));
    assert!(out.contains("2 shots: 2 key images to draw, 2 clips to generate (about 6 s of video)"), "{out}");
    assert_eq!(fs::read_to_string(env.project("p/timeline.json")).unwrap(), ANIME_TIMELINE, "marks stay out of the timeline");
}

#[test]
fn a_dry_run_writes_nothing() {
    let env = anime_project();
    // Key images already drawn: planning then looks at the clips as well.
    env.fake_workers(r#"{"seconds":6,"usd":null}"#);
    env.ok(&KEYFRAMES);
    for dir in ["p/work", "p/clips"] {
        fs::remove_dir_all(env.project(dir)).ok();
    }
    let before = snapshot(&env.home);
    let out = env.ok(&anime_args(&[]));
    assert!(out.contains("0 key images to draw, 2 clips"), "{out}");
    assert_eq!(snapshot(&env.home), before);
}

const KEYFRAMES: [&str; 7] = ["anime", "p", "--backend", "openrouter", "--image-model", "i/m", "--keyframes-only"];

#[test]
fn key_images_need_no_character_portrait() {
    let env = anime_project();
    env.fake_workers("");
    env.ok(&KEYFRAMES);
    assert!(env.project("p/anime/color/reference.png").exists());
}

#[test]
fn a_project_named_as_its_own_style_keeps_its_images() {
    let env = anime_project();
    env.fake_workers("");
    env.ok(&KEYFRAMES);
    let before = snapshot(&env.project("p/anime"));
    env.ok(&[&KEYFRAMES[..], &["--style-from", "p"]].concat());
    assert_eq!(snapshot(&env.project("p/anime")), before);
}

#[test]
fn another_style_counts_as_images_to_draw() {
    let env = anime_project();
    env.fake_workers("");
    for (name, width) in [("a", 5), ("b", 6)] {
        env.ok(&["project", "new", name, "--title", "t", "--from", "ch1", "--to", "ch1", "--lang", "en"]);
        fs::create_dir_all(env.project(&format!("{name}/anime/color"))).unwrap();
        image::RgbImage::new(width, 5).save(env.project(&format!("{name}/anime/color/reference.png"))).unwrap();
    }
    env.ok(&[&KEYFRAMES[..], &["--style-from", "a"]].concat());
    let count = |from: &str| env.ok(&anime_args(&["--style-from", from]));
    assert!(count("a").contains(" 0 key images to draw"), "{}", count("a"));
    // Drawn to match another image, they are all to be paid again.
    assert!(count("b").contains(" 2 key images to draw"), "{}", count("b"));
}

#[test]
fn anime_holds_the_limit_to_what_the_model_bills() {
    let paid = |bill: &str, limit: &[&str]| {
        let env = anime_project();
        env.fake_workers(bill);
        let mut args = anime_args(limit);
        args.retain(|a| *a != "--dry-run");
        let out = text(&env.run(&args));
        (env.tasks().contains("draw"), out)
    };
    // The shots last 6 s, but the model only makes 5 s clips.
    let (drawn, out) = paid(r#"{"seconds":10.0,"usd":4.0}"#, &["--max-seconds", "6"]);
    assert!(!drawn && out.contains("10 s of video, over --max-seconds 6"), "{out}");
    let (drawn, out) = paid(r#"{"seconds":null,"usd":null}"#, &["--max-seconds", "6"]);
    assert!(!drawn && out.contains("does not publish its clip lengths"), "{out}");
    let (drawn, out) = paid(r#"{"seconds":10.0,"usd":4.0}"#, &["--max-seconds", "10"]);
    assert!(drawn && out.contains("10 s of video to be billed, about $4.00"), "{out}");
    let (drawn, out) = paid(r#"{"seconds":null,"usd":null}"#, &[]);
    assert!(drawn, "{out}");
}

#[test]
fn a_dry_run_gives_the_bill_when_the_worker_is_installed() {
    let env = anime_project();
    env.fake_workers(r#"{"seconds":6,"usd":0.396}"#);
    env.fake_tool("node", "echo v24.0.0");
    let workers = env.dir.path().join("workers");
    let run = || {
        let path = format!("{}:{}", env.bin.display(), std::env::var("PATH").unwrap());
        let out = Command::new(env!("CARGO_BIN_EXE_manga"))
            .args(["anime", "p", "--dry-run", "--backend", "connect", "--provider", "fal", "--image-model", "i/m", "--video-model", "v/m"])
            .envs([("MANGA_HOME", env.home.as_os_str()), ("MANGA_WORKERS", workers.as_os_str()), ("PATH", path.as_ref())])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let before = snapshot(&env.home);
    assert!(run().contains("bills more than that"), "nothing is installed to ask");
    fs::create_dir_all(workers.join("connect/node_modules")).unwrap();
    fs::create_dir_all(workers.join(".venv")).unwrap();
    fs::write(workers.join("connect/package-lock.json"), "{}").unwrap();
    // The digest of that lockfile: its packages are installed.
    fs::write(workers.join("connect/node_modules/.manga-lock-sha256"), "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a").unwrap();
    let out = run();
    assert!(out.contains("6 s of video to be billed, about $0.40 at its listed price"), "{out}");
    assert_eq!(snapshot(&env.home), before, "a dry run writes nothing");
}

#[test]
fn anime_key_shots_only_pays_for_the_marked_shots() {
    let env = anime_project();
    let out = env.ok(&anime_args(&["--key-shots-only"]));
    assert!(out.contains("2 key images to draw, 1 clips to generate (about 3 s of video)"), "{out}");
}

#[test]
fn anime_refuses_to_start_over_the_limit() {
    let env = anime_project();
    let mut args = anime_args(&["--max-seconds", "5"]);
    args.retain(|a| *a != "--dry-run");
    let err = env.fails(&args);
    assert!(err.contains("over --max-seconds 5"), "{err}");
}

#[test]
fn anime_needs_the_key_before_any_work() {
    let env = anime_project();
    let mut args = anime_args(&[]);
    args.retain(|a| *a != "--dry-run");
    let out = {
        let path = format!("{}:{}", env.bin.display(), std::env::var("PATH").unwrap());
        Command::new(env!("CARGO_BIN_EXE_manga")).args(&args).current_dir(env.dir.path()).env("MANGA_HOME", &env.home).env("PATH", path).env_remove("OPENROUTER_API_KEY").output().unwrap()
    };
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains("OPENROUTER_API_KEY is not set"), "{}", text(&out));
}

#[test]
fn anime_max_duration_only_counts_what_is_kept() {
    let env = anime_project();
    let out = env.ok(&anime_args(&["--max-duration", "3"]));
    assert!(out.contains("1 shots: 1 key images to draw, 1 clips to generate (about 3 s of video)"), "{out}");
}

#[test]
fn anime_split_counts_every_part() {
    let env = anime_project();
    let out = env.ok(&anime_args(&["--max-duration", "3", "--split"]));
    assert!(out.contains("2 shots: 2 key images to draw, 2 clips"), "{out}");
}

#[test]
fn split_needs_a_duration() {
    let env = anime_project();
    let out = env.run(&anime_args(&["--split"]));
    assert!(!out.status.success());
    assert!(text(&out).contains("--max-duration"), "{}", text(&out));
}

#[test]
fn anime_counts_the_faces_to_remember_and_writes_nothing_on_a_dry_run() {
    let env = anime_project();
    fs::create_dir_all(env.project("p/characters")).unwrap();
    image::RgbImage::new(8, 8).save(env.project("p/characters/Kit.png")).unwrap();
    let timeline = ANIME_TIMELINE.replace(r#""mode":"motion","lines":[]},
    {"id":"p0001_k1""#, r#""mode":"motion","characters":["Kit"],"lines":[]},
    {"id":"p0001_k1""#);
    fs::write(env.project("p/timeline.json"), timeline).unwrap();
    let out = env.ok(&anime_args(&[]));
    assert!(out.contains("1 character faces to draw and remember"), "{out}");
    assert!(!env.project("p/anime.toml").exists());
}

#[test]
fn animate_stores_sound_and_characters() {
    let env = anime_project();
    env.ok(&["animate", "p", "p0001_k0", "--sound", "door knock", "--characters", "Kit,Ann"]);
    let saved = fs::read_to_string(env.project("p/timeline.json")).unwrap();
    assert!(saved.contains(r#""sound": "door knock""#), "{saved}");
    assert!(saved.contains(r#""Ann""#), "{saved}");
}

#[test]
fn anime_style_is_not_a_render_option() {
    let env = anime_project();
    let err = env.run(&["render", "p", "--style", "anime"]);
    assert!(!err.status.success());
    assert!(text(&err).contains("invalid value"), "{}", text(&err));
}

#[test]
fn an_unreadable_timeline_is_kept() {
    let env = analyzed_project();
    env.ok(&["timeline", "p"]);
    let path = env.project("p/timeline.json");
    let edited = fs::read_to_string(&path).unwrap().replace(r#""skip": false"#, r#""skip": true,"#);
    fs::write(&path, &edited).unwrap();
    let err = env.fails(&["timeline", "p"]);
    assert!(err.contains("--reset") && err.contains("line "), "{err}");
    assert_eq!(fs::read_to_string(&path).unwrap(), edited);
    env.ok(&["timeline", "p", "--reset"]);
    assert!(fs::read_to_string(&path).unwrap().contains(r#""skip": false"#));
}

/// Project `p` with two analyzed pages of one line each.
fn analyzed_project() -> Env {
    let env = Env::new();
    env.with_project("p");
    fs::create_dir_all(env.project("p/analysis")).unwrap();
    for page in ["0001", "0002"] {
        let analysis = format!(
            r#"{{"page":"{page}.png","width":16,"height":24,"panels":[{{"bbox":[0,0,16,24]}}],
            "texts":[{{"id":"{page}_t0","bbox":[1,1,9,9],"panel":0,"text":"Hello","speaker":null,"essential":true}}]}}"#
        );
        fs::write(env.project(&format!("p/analysis/{page}.json")), analysis).unwrap();
    }
    env
}

#[test]
fn disabled_voices_leave_the_timeline_silent() {
    let env = analyzed_project();
    fs::create_dir_all(env.project("p/audio")).unwrap();
    fs::write(env.project("p/audio/index.json"), r#"{"clips":{"0001_t0":["h",2.0]}}"#).unwrap();
    env.ok(&["timeline", "p"]);
    assert!(fs::read_to_string(env.project("p/timeline.json")).unwrap().contains("audio/0001_t0.wav"), "voice used while enabled");
    let cast = fs::read_to_string(env.project("p/cast.toml")).unwrap();
    fs::write(env.project("p/cast.toml"), cast.replace("enabled = true", "enabled = false")).unwrap();
    env.ok(&["timeline", "p"]);
    assert!(!fs::read_to_string(env.project("p/timeline.json")).unwrap().contains("audio/0001_t0.wav"), "voice used while disabled");
}

#[test]
fn replaced_corrections_are_kept_aside() {
    let env = analyzed_project();
    let path = env.project("p/analysis/0001.json");
    let corrected = fs::read_to_string(&path).unwrap().replace("Hello", "Corrected");
    fs::write(&path, &corrected).unwrap();
    // A worker that analyzes nothing: only what happens before it matters.
    env.fake_tool("uv", "exit 0");
    env.ok(&["analyze", "p", "--detector", "vision", "--force"]);
    env.ok(&["analyze", "p", "--detector", "vision", "--force"]);
    assert_eq!(names(&env.project("p/previous")), ["analysis-1", "analysis-2"]);
    assert_eq!(fs::read_to_string(env.project("p/previous/analysis-1/0001.json")).unwrap(), corrected);

    env.ok(&["timeline", "p"]);
    let timeline = env.project("p/timeline.json");
    let edited = fs::read_to_string(&timeline).unwrap().replace(r#""skip": false"#, r#""skip": true"#);
    fs::write(&timeline, &edited).unwrap();
    env.ok(&["timeline", "p", "--reset"]);
    assert_eq!(fs::read_to_string(env.project("p/previous/timeline-1.json")).unwrap(), edited);
}

#[test]
fn project_list_shows_what_it_cannot_open() {
    let env = Env::new();
    assert!(env.ok(&["project", "list"]).contains("manga project new"), "nothing said on a first start");
    env.with_project("good");
    env.with_project("bad");
    fs::write(env.project("bad/project.toml"), "name = ").unwrap();
    env.ok(&["story", "new", "spin", "--from", "good"]);
    let list = env.ok(&["project", "list"]);
    let line = |name: &str| list.lines().find(|l| l.starts_with(name)).unwrap_or_else(|| panic!("{name} is missing: {list}")).to_string();
    assert!(line("good").contains("2 pages"), "{list}");
    assert!(line("bad").contains("project.toml"), "{list}");
    assert!(line("spin").contains("manga story build spin"), "{list}");
}

#[test]
fn an_interrupted_voice_run_keeps_its_finished_lines() {
    let env = analyzed_project();
    let dir = env.dir.path().display().to_string();
    let worker = |line: &str, end: &str| {
        format!(
            r#"for job; do :; done
cp "$job" '{dir}/job.json'
mkdir -p '{dir}/home/projects/p/audio'
echo wav > '{dir}/home/projects/p/audio/{line}.wav'
echo '{{"{line}": 1.5}}' > "$(grep -o '"results": "[^"]*"' "$job" | cut -d'"' -f4)"
{end}"#
        )
    };
    // As with Ctrl+C, the command dies along with its worker.
    env.fake_tool("uv", &worker("0001_t0", "kill -9 $PPID"));
    assert!(!env.run(&["voice", "p"]).status.success());
    env.fake_tool("uv", &worker("0002_t0", "exit 0"));
    env.ok(&["voice", "p"]);
    let asked = fs::read_to_string(env.dir.path().join("job.json")).unwrap();
    assert!(asked.contains("0002_t0") && !asked.contains("0001_t0"), "a finished line is made again: {asked}");
    let index = fs::read_to_string(env.project("p/audio/index.json")).unwrap();
    assert!(index.contains("0001_t0") && index.contains("0002_t0"), "{index}");
    assert!(env.ok(&["voice", "p"]).contains("up to date (2 lines)"));
}

#[test]
fn a_failed_render_keeps_the_previous_video() {
    let env = analyzed_project();
    env.ok(&["timeline", "p"]);
    // Shots render, but putting them together stops halfway.
    env.fake_tool("ffmpeg", "for out; do :; done\necho cut > \"$out\"\ncase \"$*\" in *concat*) exit 1;; esac");
    fs::create_dir_all(env.project("p/out")).unwrap();
    fs::write(env.project("p/out/p.mp4"), "previous video").unwrap();
    let err = env.fails(&["render", "p"]);
    assert!(err.contains("p.mp4"), "{err}");
    assert_eq!(fs::read_to_string(env.project("p/out/p.mp4")).unwrap(), "previous video");
    assert_eq!(names(&env.project("p/out")), ["p.mp4"]);
}

#[test]
fn two_renders_at_once_do_not_mix_their_shots() {
    let env = analyzed_project();
    env.ok(&["timeline", "p", "--page-intro", "0"]);
    let started = env.dir.path().join("started");
    // Putting a.mp4 together takes a while; a "video" is the list of its shots.
    env.fake_tool(
        "ffmpeg",
        &format!(
            r#"for out; do case "$last" in -i) list=$out;; esac; last=$out; done
case "$*" in
  *concat*a.mp4) touch '{}'; sleep 3; cp "$list" "$out";;
  *concat*) cp "$list" "$out";;
  *) echo shot > "$out";;
esac"#,
            started.display()
        ),
    );
    let (a, b) = (env.dir.path().join("a.mp4"), env.dir.path().join("b.mp4"));
    std::thread::scope(|scope| {
        scope.spawn(|| env.ok(&["render", "p", "--shots", "1", "--out", a.to_str().unwrap()]));
        while !started.exists() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        env.ok(&["render", "p", "--shots", "2", "--out", b.to_str().unwrap()]);
    });
    let (a, b) = (fs::read_to_string(a).unwrap(), fs::read_to_string(b).unwrap());
    assert!(a.contains("p0001_k0") && !a.contains("p0002_k0"), "{a}");
    assert!(b.contains("p0002_k0") && !b.contains("p0001_k0"), "{b}");
}

#[test]
fn a_render_with_every_shot_skipped_fails() {
    let env = analyzed_project();
    env.ok(&["timeline", "p"]);
    let timeline = env.project("p/timeline.json");
    fs::write(&timeline, fs::read_to_string(&timeline).unwrap().replace(r#""skip": false"#, r#""skip": true"#)).unwrap();
    for extra in [&[][..], &["--max-duration", "60"], &["--max-duration", "60", "--split"]] {
        let err = env.fails(&[&["render", "p"], extra].concat());
        assert!(err.contains("no shots to render"), "{err}");
    }
}

#[test]
fn an_unusable_out_is_refused_before_any_work() {
    let env = analyzed_project();
    env.ok(&["timeline", "p"]);
    env.fake_tool("ffmpeg", "exit 1");
    let folder = env.dir.path().to_str().unwrap();
    for (out, why) in [(folder, "is a folder"), ("video", "no extension")] {
        for command in [vec!["render", "p"], vec!["anime", "p", "--dry-run", "--backend", "openrouter", "--image-model", "a/i", "--video-model", "a/v"]] {
            let err = env.fails(&[command, vec!["--out", out]].concat());
            assert!(err.contains(why), "{err}");
        }
    }
}

/// The binary in a prefix, as Homebrew installs it. Its data is in `env.home`.
fn installed(env: &Env) -> impl Fn(&[&str]) -> Output {
    let prefix = env.dir.path().join("prefix");
    fs::create_dir_all(prefix.join("bin")).unwrap();
    fs::create_dir_all(prefix.join("share/manga-anim/workers")).unwrap();
    fs::write(prefix.join("share/manga-anim/workers/pyproject.toml"), "").unwrap();
    let bin = prefix.join("bin/manga");
    fs::copy(env!("CARGO_BIN_EXE_manga"), &bin).unwrap();
    let (user, data) = (env.dir.path().join("user"), env.home.clone());
    // HOME too: nothing of the person running the tests is looked at.
    move |args| Command::new(&bin).args(args).env("HOME", &user).env("MANGA_HOME", &data).output().unwrap()
}

#[test]
fn an_installed_app_that_used_a_provider_can_be_uninstalled() {
    let env = Env::new();
    let manga = installed(&env);
    fs::create_dir_all(env.home.join("projects")).unwrap();
    fs::create_dir_all(env.home.join("connect")).unwrap();
    let out = manga(&["uninstall", "--yes"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!env.home.exists());
}

#[test]
fn a_refused_uninstall_removes_nothing() {
    let env = Env::new();
    let manga = installed(&env);
    fs::create_dir_all(env.home.join("holiday photos")).unwrap();
    let link = env.dir.path().join("user/.claude/skills/manga");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(env.dir.path().canonicalize().unwrap().join("prefix/share/manga-anim/skills/manga"), &link).unwrap();
    let out = manga(&["uninstall", "--yes"]);
    assert!(!out.status.success() && text(&out).contains("holiday photos"), "{}", text(&out));
    assert!(fs::read_link(&link).is_ok(), "the skill is gone although nothing was to be removed");
}

#[test]
fn uninstall_names_the_data_it_leaves() {
    let env = Env::new();
    env.with_project("p");
    let out = env.ok(&["uninstall"]);
    assert!(out.contains("to keep:") && out.contains(env.home.to_str().unwrap()), "{out}");
}

#[test]
fn doctor_gives_commands_for_the_venv_in_use() {
    let env = Env::new();
    let out = text(&installed(&env)(&["doctor"]));
    let commands: Vec<&str> = out.lines().filter(|l| l.contains("uv sync")).collect();
    assert_eq!(commands.len(), 3, "{out}");
    let venv = env.home.join("venv").display().to_string();
    assert!(commands.iter().all(|c| c.contains(&venv)), "{out}");
}

/// Stops `manga read` when the test ends, however it ends.
struct Reader(std::process::Child);

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

#[test]
fn the_reader_refuses_to_save_over_a_newer_version() {
    use std::io::{BufRead, BufReader};
    let env = analyzed_project();
    let child = Command::new(env!("CARGO_BIN_EXE_manga"))
        .args(["read", "p", "--port", "0", "--no-open"])
        .env("MANGA_HOME", &env.home)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = Reader(child);
    let mut line = String::new();
    // The command prints its address first, or stops and closes its output.
    BufReader::new(reader.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let url = line.split_whitespace().find(|w| w.starts_with("http://")).unwrap_or_else(|| panic!("no address in {line:?}")).to_string();
    let http = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(10)).no_proxy().build().unwrap();
    let page = format!("{url}/api/analysis/0");
    let path = env.project("p/analysis/0001.json");

    let opened = http.get(&page).send().unwrap();
    let version = opened.headers().get("etag").expect("no version").clone();
    let body = opened.text().unwrap();
    let put = |text: &str, version: &reqwest::header::HeaderValue| {
        http.put(&page).header("content-type", "application/json").header("if-match", version).body(body.replace("Hello", text)).send().unwrap()
    };
    let saved = put("First tab", &version);
    assert_eq!(saved.status(), 204);
    let refused = put("Second tab", &version);
    assert_eq!(refused.status(), 412);
    assert_eq!(refused.headers().get("etag"), saved.headers().get("etag"), "which version is in the way is not said");
    assert!(fs::read_to_string(&path).unwrap().contains("First tab"));
    assert_eq!(put("First tab again", saved.headers().get("etag").unwrap()).status(), 204);

    fs::write(&path, "{ broken").unwrap();
    let answer = http.get(&page).send().unwrap();
    assert_eq!(answer.status(), 500, "a broken analysis is not a missing one");
    assert!(answer.text().unwrap().contains("0001.json"));
    fs::remove_file(&path).unwrap();
    assert_eq!(http.get(&page).send().unwrap().status(), 404);
}

#[test]
fn a_mistake_in_the_voices_names_the_file() {
    let env = analyzed_project();
    for cast in ["narrator = ", "narrator = \"af_heart@fast\"\npool = []"] {
        fs::write(env.project("p/cast.toml"), cast).unwrap();
        let err = env.fails(&["timeline", "p"]);
        assert!(err.contains("cast.toml"), "{err}");
    }
}

#[test]
fn story_new_does_not_take_over_a_regular_project() {
    let env = Env::new();
    env.with_project("src");
    env.ok(&["project", "new", "other", "--title", "t", "--from", "ch1", "--to", "ch1", "--lang", "en"]);
    let err = env.fails(&["story", "new", "other", "--from", "src"]);
    assert!(err.contains("already exists"), "{err}");
    assert!(!env.project("other/story.json").exists());
}

/// A spin-off `spin` of three panels, drawn by a fake OpenRouter model.
fn drawn_story() -> Env {
    let env = Env::new();
    env.with_project("src");
    env.ok(&["story", "new", "spin", "--from", "src"]);
    env.fake_workers("{}");
    let out = env.ok(&["story", "build", "spin", "--backend", "openrouter", "--model", "a/b"]);
    assert!(!out.contains("not drawn yet"), "{out}");
    env
}

#[test]
fn recomposing_a_story_keeps_the_panels_of_another_model() {
    let env = drawn_story();
    let page = fs::read(env.project("spin/pages/0001.png")).unwrap();
    let out = env.ok(&["story", "build", "spin", "--no-draw"]);
    assert!(!out.contains("not drawn yet"), "drawn panels turned gray: {out}");
    assert_eq!(fs::read(env.project("spin/pages/0001.png")).unwrap(), page);
}

#[test]
fn story_build_keeps_corrections_aside() {
    let env = drawn_story();
    env.ok(&["story", "build", "spin", "--no-draw"]);
    assert!(!env.project("spin/previous").exists(), "nothing was corrected yet");
    let path = env.project("spin/analysis/0001.json");
    let corrected = fs::read_to_string(&path).unwrap().replace("\"…\"", "\"Corrected\"");
    fs::write(&path, &corrected).unwrap();
    let out = env.ok(&["story", "build", "spin", "--no-draw"]);
    assert!(out.contains("previous/analysis-1"), "{out}");
    assert_eq!(fs::read_to_string(env.project("spin/previous/analysis-1/0001.json")).unwrap(), corrected);
}

#[test]
fn a_damaged_panel_does_not_cost_the_pages() {
    let env = drawn_story();
    for panel in names(&env.project("spin/panels")).iter().filter(|n| n.ends_with(".png")) {
        fs::write(env.project("spin/panels").join(panel), b"cut short").unwrap();
    }
    let err = env.fails(&["story", "build", "spin", "--backend", "openrouter", "--model", "a/b"]);
    assert!(err.contains("unreadable panel"), "{err}");
    assert_eq!(names(&env.project("spin/pages")), ["0001.png"]);
    assert_eq!(names(&env.project("spin/analysis")), ["0001.json"]);
}

#[test]
fn characters_with_similar_names_keep_their_own_portrait() {
    let env = Env::new();
    env.with_project("src");
    fs::create_dir_all(env.project("src/characters")).unwrap();
    for (i, name) in ["Ann", "Ann!"].iter().enumerate() {
        image::RgbImage::new(10 + i as u32, 8).save(env.project(&format!("src/characters/{name}.png"))).unwrap();
    }
    env.ok(&["story", "new", "spin", "--from", "src"]);
    let widths: Vec<u32> = names(&env.project("spin/refs")).iter().map(|n| image::image_dimensions(env.project("spin/refs").join(n)).unwrap().0).collect();
    assert_eq!(widths.len(), 2, "one portrait replaced the other");
}

#[test]
fn story_name_without_letters_is_refused() {
    let env = Env::new();
    env.with_project("src");
    env.fails(&["story", "new", "???", "--from", "src"]);
    assert!(!env.home.join("projects/story.json").exists());
}

#[test]
fn story_build_refuses_unknown_pages() {
    let env = Env::new();
    env.with_project("src");
    env.ok(&["story", "new", "spin", "--from", "src"]);
    for page in ["0", "99"] {
        let err = env.fails(&["story", "build", "spin", "--pages", page]);
        assert!(err.contains("the story has 1 pages"), "{err}");
    }
}
