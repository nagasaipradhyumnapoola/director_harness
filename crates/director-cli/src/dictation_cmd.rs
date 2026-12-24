//! `director dictation`: speech to text on this computer (row O-J04).
//!
//! What was said is heard by whisper.cpp, a program that runs here: no sound
//! and no text leaves the computer. The program and its model are fetched
//! once, when the user asks for them, each by a checksum written down here.
//! One the user has installed already is used instead.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use director_core::home;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const TAG: &str = "b5907";
const FROM: &str = "https://github.com/ggml-org/whisper.cpp/releases/download/b5907";
const MODELS_FROM: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
/// Another place for all of it, such as a company's mirror: a JSON file with
/// `program` and `models`, each a `url`, `sha256` and `size`.
const SOURCE: &str = "DIRECTOR_DICTATION_SOURCE";
/// The program itself, for a build of one's own.
const PROGRAM: &str = "DIRECTOR_WHISPER";
/// Five minutes of sound take less.
const MAX_SOUND: u64 = 25 * 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(180);
/// A fetch that wrote nothing for this long was ended.
const STALE_SECS: u64 = 30;

#[derive(Args)]
pub struct DictationArgs {
    #[command(subcommand)]
    action: Option<Action>,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Action {
    /// Fetches what dictation needs: the program, unless there is one, and a
    /// model. The model is then the one that is used.
    Get {
        /// tiny, base, small or large.
        #[arg(default_value = "base")]
        model: String,
    },
    /// Chooses the model, the language and words to expect.
    Set {
        /// One that was fetched, or the file of a model of your own.
        #[arg(long)]
        model: Option<String>,
        /// Such as en or es; auto finds it out each time.
        #[arg(long)]
        language: Option<String>,
        /// Names and terms, so they are written as you write them.
        #[arg(long)]
        words: Option<String>,
    },
    /// Writes down what is said in a WAV file.
    Hear { file: PathBuf },
    /// Deletes a model, or with no name all that was fetched.
    Remove { model: Option<String> },
}

struct Model {
    id: &'static str,
    name: &'static str,
    about: &'static str,
    file: &'static str,
    sha256: &'static str,
    size: u64,
}

const MODELS: [Model; 4] = [
    Model {
        id: "tiny",
        name: "Tiny",
        about: "Fastest, and the least exact",
        file: "ggml-tiny-q5_1.bin",
        sha256: "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7",
        size: 32_152_673,
    },
    Model {
        id: "base",
        name: "Base",
        about: "Good for clear speech",
        file: "ggml-base-q5_1.bin",
        sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
        size: 59_707_625,
    },
    Model {
        id: "small",
        name: "Small",
        about: "Better with accents and terms, slower",
        file: "ggml-small-q5_1.bin",
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        size: 190_085_487,
    },
    Model {
        id: "large",
        name: "Large, turbo",
        about: "The most exact, for a fast computer",
        file: "ggml-large-v3-turbo-q5_0.bin",
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        size: 574_041_195,
    },
];

/// The build of whisper.cpp for this computer: its file, checksum and size.
/// For a Mac there is none; Homebrew has it.
fn build() -> Option<(&'static str, &'static str, u64)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some((
            "whisper-bin-x64.zip",
            "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
            9_168_428,
        )),
        ("windows", "aarch64") => Some((
            "whisper-bin-win-cpu-arm64.zip",
            "4e522946827dcbc517d3cd7ee8d6cfe760e8143076924ac8513622694aa3ccfd",
            4_379_517,
        )),
        ("linux", "x86_64") => Some((
            "whisper-bin-ubuntu-x64.tar.gz",
            "a6199027fe5b4239c84171d2bca4c0ff44ec86a515494d5a39b237b212d429bd",
            10_413_708,
        )),
        ("linux", "aarch64") => Some((
            "whisper-bin-ubuntu-arm64.tar.gz",
            "da2e86ac058e1db0281167355428665b82c0d92e4506d186a3894bec55ceefef",
            4_623_550,
        )),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    model: String,
    language: String,
    words: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: "base".into(),
            language: "auto".into(),
            words: String::new(),
        }
    }
}

/// What is fetched from where.
#[derive(Debug, Clone, Deserialize)]
struct Wanted {
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Source {
    program: Option<Wanted>,
    models: std::collections::BTreeMap<String, Wanted>,
}

struct Place {
    dir: PathBuf,
}

impl Place {
    fn new(home: &Path) -> Self {
        Self {
            dir: home.join("dictation"),
        }
    }

    fn settings(&self) -> Settings {
        std::fs::read(self.dir.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn keep(&self, s: &Settings) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let new = self.dir.join("settings.json.new");
        std::fs::write(&new, serde_json::to_vec_pretty(s)?)?;
        std::fs::rename(new, self.dir.join("settings.json"))?;
        Ok(())
    }

    fn own_program(&self) -> PathBuf {
        self.dir.join(format!("whisper-{TAG}"))
    }

    /// The program, the user's own before the one that was fetched.
    fn program(&self) -> Option<PathBuf> {
        if let Some(p) = std::env::var_os(PROGRAM) {
            return Some(p.into());
        }
        let name = format!("whisper-cli{}", std::env::consts::EXE_SUFFIX);
        director_agents::detect::which("whisper-cli").or_else(|| find(&self.own_program(), &name))
    }

    fn model_file(&self, m: &Model) -> PathBuf {
        self.dir.join("models").join(m.file)
    }

    /// The file of the model that is chosen, when it is there.
    fn model(&self, chosen: &str) -> Option<PathBuf> {
        let file = match MODELS.iter().find(|m| m.id == chosen) {
            Some(m) => self.model_file(m),
            None => PathBuf::from(chosen),
        };
        file.is_file().then_some(file)
    }

    fn getting(&self) -> Option<Value> {
        let v: Value =
            serde_json::from_slice(&std::fs::read(self.dir.join("getting.json")).ok()?).ok()?;
        let at = v["at"].as_u64()?;
        (now_secs().saturating_sub(at) < STALE_SECS)
            .then(|| json!({"done": v["done"], "total": v["total"]}))
    }

    fn status(&self) -> Value {
        let s = self.settings();
        let program = self.program();
        let models: Vec<Value> = MODELS
            .iter()
            .map(|m| {
                json!({"id": m.id, "name": m.name, "about": m.about, "size": m.size,
                    "there": self.model_file(m).is_file()})
            })
            .collect();
        let ready = program.is_some() && self.model(&s.model).is_some();
        // Without a build for this computer, how the user gets one.
        let install = (program.is_none() && build().is_none() && !has_source())
            .then_some("brew install whisper-cpp");
        json!({"ready": ready, "program": program, "install": install, "models": models,
            "model": s.model, "language": s.language, "words": s.words,
            "getting": self.getting()})
    }
}

fn has_source() -> bool {
    std::env::var_os(SOURCE).is_some()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A file of that name in `dir` or a folder in it.
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    let all: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    let here = dir.join(name);
    if here.is_file() {
        return Some(here);
    }
    all.iter()
        .filter(|p| p.is_dir())
        .find_map(|p| Some(p.join(name)).filter(|f| f.is_file()))
}

/// Tells how far it is, to who asks for the status meanwhile and to who
/// watches.
struct Progress<'a> {
    place: &'a Place,
    done: u64,
    total: u64,
    said: Option<Instant>,
    shown: bool,
}

impl Progress<'_> {
    fn tell(&mut self, more: u64) {
        self.done += more;
        if self
            .said
            .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
        {
            return;
        }
        self.said = Some(Instant::now());
        let v = json!({"done": self.done, "total": self.total, "at": now_secs()});
        // Read by others while it is written: whole, or the one before.
        let new = self.place.dir.join("getting.new");
        if std::fs::write(&new, v.to_string()).is_ok() {
            let _ = std::fs::rename(new, self.place.dir.join("getting.json"));
        }
        if self.shown {
            eprint!("\r{} of {} MB", self.done >> 20, self.total >> 20);
        }
    }
}

impl Drop for Progress<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.place.dir.join("getting.json"));
        if self.shown {
            eprintln!();
        }
    }
}

/// Fetches a file, and leaves nothing when it is not the one that was meant.
async fn fetch(http: &reqwest::Client, w: &Wanted, to: &Path, p: &mut Progress<'_>) -> Result<()> {
    if !crate::update_cmd::allowed(&w.url) {
        bail!("refusing {}: it must be https", w.url);
    }
    let part = to.with_extension("part");
    let got = async {
        let mut r = http.get(&w.url).send().await?.error_for_status()?;
        let mut f = std::fs::File::create(&part)?;
        let (mut sum, mut n) = (Sha256::new(), 0u64);
        while let Some(b) = r.chunk().await? {
            n += b.len() as u64;
            if n > w.size {
                bail!("it is larger than it should be");
            }
            sum.update(&b);
            f.write_all(&b)?;
            p.tell(b.len() as u64);
        }
        f.sync_all()?;
        let sum: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if sum != w.sha256 {
            bail!("it is not the file that was expected, so it was not kept");
        }
        std::fs::rename(&part, to)?;
        Ok(())
    };
    let done = got.await;
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.with_context(|| format!("fetching {}", w.url))
}

/// Unpacks the program with the system's `tar`, which reads both kinds.
async fn unpack(archive: &Path, to: &Path) -> Result<()> {
    let new = to.with_extension("new");
    let _ = std::fs::remove_dir_all(&new);
    std::fs::create_dir_all(&new)?;
    // Not one of Git, which takes `C:` for a machine.
    let tar = std::env::var_os("SystemRoot")
        .filter(|_| cfg!(windows))
        .map_or_else(
            || PathBuf::from("tar"),
            |r| Path::new(&r).join("System32").join("tar.exe"),
        );
    let mut c = quiet(&tar);
    c.arg("-xf").arg(archive).arg("-C").arg(&new);
    let out = c.output().await.context("starting tar")?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&new);
        bail!(
            "unpacking failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let _ = std::fs::remove_dir_all(to);
    std::fs::rename(&new, to)?;
    Ok(())
}

fn quiet(program: &Path) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(program);
    c.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

async fn get(place: &Place, id: &str, shown: bool) -> Result<()> {
    let m = MODELS
        .iter()
        .find(|m| m.id == id)
        .ok_or_else(|| anyhow!("no model is called {id}: tiny, base, small or large"))?;
    if place.getting().is_some() {
        bail!("it is being fetched already");
    }
    let http = crate::update_cmd::client()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()?;
    let mut source = Source::default();
    if let Ok(url) = std::env::var(SOURCE) {
        if !crate::update_cmd::allowed(&url) {
            bail!("refusing {url}: it must be https");
        }
        let r = http.get(&url).send().await?.error_for_status()?;
        source = serde_json::from_slice(&r.bytes().await?)
            .with_context(|| format!("{url} is not a list of files"))?;
    }
    let program = match place.program() {
        Some(_) => None,
        None => Some(
            source
                .program
                .or_else(|| {
                    build().map(|(file, sha256, size)| Wanted {
                        url: format!("{FROM}/{file}"),
                        sha256: sha256.into(),
                        size,
                    })
                })
                .ok_or_else(|| anyhow!("install it first: brew install whisper-cpp"))?,
        ),
    };
    let file = place.model_file(m);
    let model = (!file.is_file()).then(|| {
        source.models.remove(id).unwrap_or_else(|| Wanted {
            url: format!("{MODELS_FROM}/{}", m.file),
            sha256: m.sha256.into(),
            size: m.size,
        })
    });
    std::fs::create_dir_all(place.dir.join("models"))?;
    let total = [&program, &model].into_iter().flatten().map(|w| w.size);
    let mut p = Progress {
        place,
        done: 0,
        total: total.sum(),
        said: None,
        shown,
    };
    p.tell(0);
    if let Some(w) = program {
        let archive = place.dir.join("program.archive");
        fetch(&http, &w, &archive, &mut p).await?;
        let done = unpack(&archive, &place.own_program()).await;
        let _ = std::fs::remove_file(&archive);
        done?;
    }
    if let Some(w) = model {
        fetch(&http, &w, &file, &mut p).await?;
    }
    drop(p);
    if place.program().is_none() {
        bail!("what was fetched has no whisper-cli in it");
    }
    let mut s = place.settings();
    s.model = id.to_owned();
    place.keep(&s)
}

/// What was said, without the notes on sounds that are no words.
fn words(heard: &str) -> String {
    heard
        .lines()
        .map(str::trim)
        .filter(|l| {
            let sound = l.starts_with(['[', '(', '*', '♪']) && l.ends_with([']', ')', '*', '♪']);
            !l.is_empty() && !sound
        })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn hear(place: &Place, file: &Path) -> Result<String> {
    let s = place.settings();
    let (Some(program), Some(model)) = (place.program(), place.model(&s.model)) else {
        bail!("dictation is not set up yet: director dictation get");
    };
    let len = std::fs::metadata(file)
        .with_context(|| format!("reading {}", file.display()))?
        .len();
    if len > MAX_SOUND {
        bail!("that is too long: at most five minutes at once");
    }
    let mut head = [0u8; 12];
    let mut f = std::fs::File::open(file)?;
    std::io::Read::read_exact(&mut f, &mut head).context("that is not a WAV file")?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        bail!("that is not a WAV file");
    }
    let out = tempfile::tempdir()?;
    let text = out.path().join("said");
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().div_ceil(2));
    let mut c = quiet(&program);
    c.arg("-m")
        .arg(&model)
        .arg("-f")
        .arg(file)
        .args(["-l", &s.language, "-t", &threads.min(8).to_string()])
        .args(["-nt", "-np", "-sns", "-otxt", "-of"])
        .arg(&text);
    if !s.words.trim().is_empty() {
        c.args(["--prompt", s.words.trim()]);
    }
    if let Some(dir) = program.parent().filter(|_| cfg!(target_os = "linux")) {
        // Its libraries lie beside it.
        c.env("LD_LIBRARY_PATH", dir);
    }
    let o = tokio::time::timeout(PATIENCE, c.output())
        .await
        .map_err(|_| anyhow!("it took too long: a smaller model is faster"))?
        .with_context(|| format!("starting {}", program.display()))?;
    if !o.status.success() {
        let why = String::from_utf8_lossy(&o.stderr);
        let why = why.lines().rfind(|l| !l.trim().is_empty());
        bail!(
            "whisper-cli failed: {}",
            why.unwrap_or("it did not say why")
        );
    }
    let said = std::fs::read(text.with_extension("txt")).context("whisper-cli wrote nothing")?;
    Ok(words(&String::from_utf8_lossy(&said)))
}

pub async fn run(args: DictationArgs) -> Result<()> {
    let home = home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")?;
    let place = Place::new(&home);
    match args.action {
        None => {}
        Some(Action::Get { model }) => {
            get(&place, &model, !args.json).await?;
        }
        Some(Action::Set {
            model,
            language,
            words,
        }) => {
            let mut s = place.settings();
            if let Some(m) = model {
                if place.model(&m).is_none() {
                    bail!("{m} is not there: director dictation get");
                }
                s.model = m;
            }
            if let Some(l) = language {
                if !(2..=4).contains(&l.len()) || !l.chars().all(|c| c.is_ascii_lowercase()) {
                    bail!("a language is written like en or es, or auto");
                }
                s.language = l;
            }
            if let Some(w) = words {
                if w.len() > 1000 {
                    bail!("that are too many words: at most 1000 characters");
                }
                s.words = w;
            }
            place.keep(&s)?;
        }
        Some(Action::Hear { file }) => {
            let text = hear(&place, &file).await?;
            if args.json {
                println!("{}", json!({ "text": text }));
            } else {
                println!("{text}");
            }
            return Ok(());
        }
        Some(Action::Remove { model: Some(id) }) => {
            let m = MODELS.iter().find(|m| m.id == id);
            let m = m.ok_or_else(|| anyhow!("no model is called {id}"))?;
            std::fs::remove_file(place.model_file(m)).with_context(|| format!("removing {id}"))?;
        }
        Some(Action::Remove { model: None }) => {
            for d in [place.own_program(), place.dir.join("models")] {
                if d.exists() {
                    std::fs::remove_dir_all(&d)
                        .with_context(|| format!("removing {}", d.display()))?;
                }
            }
        }
    }
    let v = place.status();
    if args.json {
        println!("{v}");
        return Ok(());
    }
    if v["ready"] == true {
        println!("Dictation is ready, with the model {}.", text(&v["model"]));
    } else if let Some(how) = v["install"].as_str() {
        println!("Dictation needs whisper.cpp: {how}, then director dictation get");
    } else {
        println!("Dictation is not set up: director dictation get [tiny|base|small|large]");
    }
    for m in v["models"].as_array().into_iter().flatten() {
        println!(
            "  {:<6} {:>4} MB  {}{}",
            text(&m["id"]),
            m["size"].as_u64().unwrap_or(0) >> 20,
            text(&m["about"]),
            if m["there"] == true { " (here)" } else { "" }
        );
    }
    Ok(())
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_words_are_written_down() {
        let heard = " Fix the price.\n\n [BLANK_AUDIO]\n (door closes)\n ♪ la la ♪\n And (please) test it.\n";
        assert_eq!(words(heard), "Fix the price. And (please) test it.");
        assert_eq!(words("[MUSIC]\n"), "");
    }

    #[test]
    fn a_model_of_ones_own_counts_when_it_is_there() {
        let t = tempfile::tempdir().expect("tmp");
        let place = Place::new(t.path());
        assert_eq!(place.settings().model, "base");
        assert!(place.model("base").is_none());
        let own = t.path().join("mine.bin");
        std::fs::write(&own, "x").expect("write");
        assert_eq!(place.model(own.to_str().expect("utf-8")), Some(own));
        assert!(place.model("no-such").is_none());
    }
}
