//! `director plugins`: views, commands and themes that others wrote (row
//! O-J05).

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use director_core::plugins::{self, Installed, Looked, MANIFEST, Manifest, May};
use director_core::{catalogs, home};

#[derive(Args)]
pub struct PluginsArgs {
    #[command(subcommand)]
    action: Option<Action>,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Action {
    /// Installs one from a catalog, by its id, or from a folder or a Git
    /// address, after it said what the plugin adds and may do. `address#v1.2`
    /// takes a tag, a branch or a commit, `address#v1.2:folder` a folder in
    /// it.
    Add {
        from: String,
        /// Only from the catalog with this address.
        #[arg(long, value_name = "ADDRESS")]
        catalog: Option<String>,
        /// Another version than the newest that the catalog lists.
        #[arg(long)]
        version: Option<String>,
        /// Without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Looks for a newer version where the plugin is from. Without one, says
    /// what is newer in all catalogs.
    Update {
        id: Option<String>,
        #[arg(long)]
        yes: bool,
    },
    /// What the catalogs list.
    Find {
        /// Words to look for.
        words: Vec<String>,
        /// Only in the catalog with this address.
        #[arg(long, value_name = "ADDRESS")]
        catalog: Option<String>,
    },
    /// The catalogs plugins are listed in: Git repositories with a
    /// `director-catalog.json`.
    Catalog {
        #[command(subcommand)]
        action: Option<CatalogAction>,
    },
    /// What happens when a catalog lists a newer version of an installed
    /// plugin. Without one, says what is chosen.
    Newer {
        #[arg(value_enum)]
        how: Option<How>,
    },
    /// Begins a plugin in a new folder.
    Create {
        folder: PathBuf,
        #[arg(long, value_enum, default_value = "view")]
        kind: Kind,
        /// What people call it (default: the folder's name).
        #[arg(long)]
        name: Option<String>,
    },
    /// Prints how a catalog lists the plugin in a folder, as it is in the
    /// last commit there.
    Release {
        #[arg(default_value = ".")]
        folder: PathBuf,
    },
    /// Goes back to the version before.
    Back {
        id: String,
    },
    On {
        id: String,
    },
    Off {
        id: String,
    },
    Remove {
        id: String,
    },
    /// Says what is wrong with the plugin in a folder, or with a catalog
    /// file, for who writes one.
    Check {
        #[arg(default_value = ".")]
        folder: PathBuf,
    },
}

#[derive(Subcommand)]
enum CatalogAction {
    /// Adds one by its Git address.
    Add {
        address: String,
        /// The branch, tag or commit to follow.
        #[arg(long = "ref", default_value = "HEAD")]
        at: String,
    },
    /// Reads them anew, all or one.
    Refresh { address: Option<String> },
    /// Forgets one. What was installed from it stays.
    Remove { address: String },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum How {
    /// Nobody looks.
    Off,
    /// Director looks once a day and says so.
    Say,
    /// Director installs it, unless it wants to do more than before.
    Install,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Kind {
    View,
    Command,
    Theme,
}

const PAGE: &str = r#"<!doctype html>
<meta charset="utf-8">
<link rel="stylesheet" href="director.css">
<h1>Hello</h1>
<p id="out">Reading…</p>
<script src="director.js"></script>
<script>
  // What it may ask for is in "may" of director-plugin.json.
  director.files().then(
    (all) => (document.getElementById("out").textContent = `${all.length} files`),
    (e) => (document.getElementById("out").textContent = e.message),
  );
</script>
"#;
const THEME: &str = "background = 101218
foreground = d8dee9
cursor-color = d8dee9
palette = 0=#1b1f2a
palette = 1=#e06c75
palette = 2=#98c379
palette = 3=#e5c07b
palette = 4=#61afef
palette = 5=#c678dd
palette = 6=#56b6c2
palette = 7=#abb2bf
";

fn create(folder: &std::path::Path, kind: Kind, name: Option<String>) -> Result<Manifest> {
    if folder.exists() && std::fs::read_dir(folder)?.next().is_some() {
        bail!("{} is not empty", folder.display());
    }
    let last = std::path::absolute(folder)?;
    let last = last
        .file_name()
        .and_then(|n| n.to_str())
        .context("the folder needs a name")?;
    let id: String = last
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    let mut m = serde_json::json!({
        "id": id.trim_matches('-'),
        "name": name.unwrap_or_else(|| last.to_owned()),
        "version": "0.1.0",
        "description": "",
        "publisher": "",
    });
    let file = match kind {
        Kind::View => {
            m["views"] =
                serde_json::json!([{"id": "main", "name": m["name"], "page": "web/index.html"}]);
            m["may"] = serde_json::json!(["files"]);
            Some(("web/index.html", PAGE))
        }
        Kind::Theme => {
            m["themes"] = serde_json::json!(["themes/dark.conf"]);
            Some(("themes/dark.conf", THEME))
        }
        Kind::Command => {
            m["commands"] = serde_json::json!([
                {"name": "Explain this project", "task": "Read this project and explain it in a page."}
            ]);
            None
        }
    };
    std::fs::create_dir_all(folder)?;
    if let Some((path, text)) = file {
        let f = folder.join(path);
        std::fs::create_dir_all(f.parent().context("no folder")?)?;
        std::fs::write(f, text)?;
    }
    std::fs::write(
        folder.join(MANIFEST),
        serde_json::to_string_pretty(&m)? + "\n",
    )?;
    plugins::manifest(folder).map_err(|e| anyhow!(e))
}

fn catalog_line(c: &catalogs::Catalog) {
    println!(
        "{} ({} plugins)\n  {}, {}",
        c.name,
        c.plugins.len(),
        c.url,
        c.at
    );
    println!("  commit {}", c.commit);
    if let Some(f) = &c.failed {
        println!("  the last look failed: {f}");
    }
    for s in &c.skipped {
        println!("  left out: {s}");
    }
}

fn catalog(home: &std::path::Path, action: Option<CatalogAction>, json: bool) -> Result<()> {
    let e = |s: String| anyhow!(s);
    let all = match action {
        None => catalogs::all(home).map_err(e)?,
        Some(CatalogAction::Add { address, at }) => {
            vec![catalogs::add(home, &address, &at).map_err(e)?]
        }
        Some(CatalogAction::Refresh { address }) => {
            catalogs::refresh(home, address.as_deref()).map_err(e)?
        }
        Some(CatalogAction::Remove { address }) => {
            catalogs::remove(home, &address).map_err(e)?;
            catalogs::all(home).map_err(e)?
        }
    };
    if json {
        println!("{}", serde_json::to_string(&all)?);
    } else if all.is_empty() {
        println!("No catalogs. Add one: director plugins catalog add GIT-ADDRESS");
    }
    for c in all.iter().filter(|_| !json) {
        catalog_line(c);
    }
    Ok(())
}

fn find(home: &std::path::Path, words: &[String], only: Option<&str>, json: bool) -> Result<()> {
    let all = catalogs::all(home).map_err(|e| anyhow!(e))?;
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let mut found = Vec::new();
    for c in all.iter().filter(|c| only.is_none_or(|u| u == c.url)) {
        for p in &c.plugins {
            let text = format!(
                "{} {} {} {} {}",
                p.id,
                p.name,
                p.description,
                p.publisher,
                p.categories.join(" ")
            );
            if words.iter().all(|w| text.to_lowercase().contains(w)) {
                found.push((c, p));
            }
        }
    }
    if json {
        let all: Vec<_> = found
            .iter()
            .map(|(c, p)| serde_json::json!({"catalog": c.url, "plugin": p}))
            .collect();
        println!("{}", serde_json::to_string(&all)?);
        return Ok(());
    }
    if found.is_empty() {
        println!("Nothing found in {} catalog(s).", all.len());
    }
    for (c, p) in found {
        let newest = p.releases.first().map_or("", |r| &r.version);
        println!("{:<16} {} {newest} ({})", p.id, p.name, c.name);
        if !p.description.is_empty() {
            println!("  {}", p.description);
        }
    }
    Ok(())
}

fn what_it_adds(m: &Manifest) -> String {
    let mut out = String::new();
    let mut line = |what: &str, names: Vec<String>| {
        if !names.is_empty() {
            out.push_str(&format!("  {what}: {}\n", names.join(", ")));
        }
    };
    line("views", m.views.iter().map(|v| v.name.clone()).collect());
    let commands = m.commands.iter();
    line(
        "commands",
        commands
            .map(|c| match &c.run {
                Some(r) => format!("{} (runs {r})", c.name),
                None => c.name.clone(),
            })
            .collect(),
    );
    line("terminal themes", m.themes.clone());
    line("may", m.may.iter().map(|x| words(*x).to_owned()).collect());
    out
}

const fn words(m: May) -> &'static str {
    match m {
        May::Files => "read the project's files",
        May::Agents => "see the project's agents and their tasks",
    }
}

fn say(l: &Looked) {
    let m = &l.manifest;
    let by = if m.publisher.is_empty() {
        String::new()
    } else {
        format!(", by {}", m.publisher)
    };
    println!("{} {}{by}", m.name, m.version);
    if !m.description.is_empty() {
        println!("  {}", m.description);
    }
    print!("{}", what_it_adds(m));
    println!("  from {}", l.origin.from);
    if let Some(c) = &l.origin.commit {
        println!("  commit {c}");
    }
    if let Some(v) = &l.now {
        println!("  installed now: {v}");
    }
}

fn install(home: &std::path::Path, l: &Looked, yes: bool, json: bool) -> Result<()> {
    let e = |s: String| anyhow!(s);
    if l.same {
        if json {
            println!("{}", serde_json::json!({ "same": true }));
        } else {
            println!(
                "{} {} is installed already.",
                l.manifest.name, l.manifest.version
            );
        }
        return Ok(());
    }
    if !json {
        say(l);
    }
    if !yes && !crate::machine_cmd::confirm("Install it?") {
        bail!("not installed; pass --yes to install without being asked");
    }
    let p = plugins::add(home, &l.origin.digest).map_err(e)?;
    told(&p, json)
}

fn told(p: &Installed, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string(p)?);
        return Ok(());
    }
    let (name, version) = p
        .manifest
        .as_ref()
        .map_or((p.id.as_str(), ""), |m| (&m.name, &m.version));
    let on = if p.on { "on" } else { "off" };
    println!("{:<16} {name} {version} ({on})", p.id);
    if let Some(b) = &p.broken {
        println!("  cannot be used: {b}");
    }
    Ok(())
}

pub fn run(args: PluginsArgs) -> Result<()> {
    let home = home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")?;
    let e = |s: String| anyhow!(s);
    let p = match args.action {
        None => {
            let all = plugins::all(&home).map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string(&all)?);
            } else if all.is_empty() {
                println!("No plugins. Add one: director plugins add FOLDER-OR-GIT-ADDRESS");
            }
            for p in all.iter().filter(|_| !args.json) {
                told(p, false)?;
            }
            return Ok(());
        }
        Some(Action::Add {
            from,
            catalog,
            version,
            yes,
        }) => {
            let listed = catalog.is_some()
                || version.is_some()
                || (!std::path::Path::new(&from).exists() && !from.contains([':', '/', '\\']));
            let l = if listed {
                catalogs::look(&home, &from, catalog.as_deref(), version.as_deref())
            } else {
                plugins::look(&home, &from)
            };
            return install(&home, &l.map_err(e)?, yes, args.json);
        }
        Some(Action::Catalog { action }) => return catalog(&home, action, args.json),
        Some(Action::Find { words, catalog }) => {
            return find(&home, &words, catalog.as_deref(), args.json);
        }
        Some(Action::Newer { how }) => {
            if let Some(h) = how {
                let to = match h {
                    How::Off => catalogs::Newer::Off,
                    How::Say => catalogs::Newer::Say,
                    How::Install => catalogs::Newer::Install,
                };
                catalogs::set_newer(&home, to).map_err(e)?;
            }
            let now = catalogs::newer(&home);
            if args.json {
                println!("{}", serde_json::json!({ "newer": now }));
            } else {
                println!(
                    "{}",
                    match now {
                        catalogs::Newer::Off => "Nobody looks for newer versions.",
                        catalogs::Newer::Say => "Director looks once a day and says so.",
                        catalogs::Newer::Install =>
                            "Director looks once a day and installs what is newer, unless it wants to do more than before.",
                    }
                );
            }
            return Ok(());
        }
        Some(Action::Create { folder, kind, name }) => {
            let m = create(&folder, kind, name)?;
            if args.json {
                println!("{}", serde_json::to_string(&m)?);
            } else {
                println!(
                    "{} is in {}. Try it: director plugins add {}",
                    m.name,
                    folder.display(),
                    folder.display()
                );
            }
            return Ok(());
        }
        Some(Action::Release { folder }) => {
            let (at, r) = catalogs::release(&folder).map_err(e)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({"source": at, "release": r}))?
            );
            return Ok(());
        }
        Some(Action::Update { id: None, .. }) => {
            catalogs::refresh(&home, None).map_err(e)?;
            let all = catalogs::updates(&home).map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string(&all)?);
            } else if all.is_empty() {
                println!("Nothing newer in the catalogs.");
            }
            for u in all.iter().filter(|_| !args.json) {
                println!("{:<16} {} {} instead of {}", u.id, u.name, u.next, u.now);
            }
            return Ok(());
        }
        Some(Action::Update { id: Some(id), yes }) => {
            let all = plugins::all(&home).map_err(e)?;
            let p = all.into_iter().find(|p| p.id == id);
            let p = p.ok_or_else(|| anyhow!("no plugin is called {id}"))?;
            let l = match &p.origin.catalog {
                Some(c) => {
                    catalogs::refresh(&home, Some(c)).map_err(e)?;
                    catalogs::look(&home, &id, Some(c), None)
                }
                None => plugins::look(&home, &p.origin.from),
            };
            return install(&home, &l.map_err(e)?, yes, args.json);
        }
        Some(Action::Check { folder })
            if folder.is_file()
                || (!folder.join(MANIFEST).exists() && folder.join(catalogs::CATALOG).exists()) =>
        {
            let file = if folder.is_file() {
                folder
            } else {
                folder.join(catalogs::CATALOG)
            };
            let (name, many, bad) = catalogs::check(&file).map_err(e)?;
            if !bad.is_empty() {
                bail!(
                    "{name} lists {many} that are fine, and:\n{}",
                    bad.join("\n")
                );
            }
            if args.json {
                println!("{}", serde_json::json!({"name": name, "plugins": many}));
            } else {
                println!("{name} is fine. It lists {many} plugin(s).");
            }
            return Ok(());
        }
        Some(Action::Check { folder }) => {
            let m = plugins::manifest(&folder).map_err(e)?;
            if args.json {
                println!("{}", serde_json::to_string(&m)?);
            } else {
                println!(
                    "{} {} is fine.\n{}",
                    m.name,
                    m.version,
                    what_it_adds(&m).trim_end()
                );
            }
            return Ok(());
        }
        Some(Action::Back { id }) => plugins::back(&home, &id).map_err(e)?,
        Some(Action::On { id }) => plugins::set_on(&home, &id, true).map_err(e)?,
        Some(Action::Off { id }) => plugins::set_on(&home, &id, false).map_err(e)?,
        Some(Action::Remove { id }) => {
            plugins::remove(&home, &id).map_err(e)?;
            if args.json {
                println!("{}", serde_json::json!({ "removed": id }));
            } else {
                println!("Removed {id}.");
            }
            return Ok(());
        }
    };
    told(&p, args.json)
}
